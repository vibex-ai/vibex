use super::*;

fn workflow_session_drawer_state() -> &'static std::sync::Mutex<std::collections::HashSet<String>> {
    static EXPANDED: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<String>>> =
        std::sync::OnceLock::new();
    EXPANDED.get_or_init(|| std::sync::Mutex::new(std::collections::HashSet::new()))
}

fn is_workflow_automation_session_title(title: &str) -> bool {
    title.starts_with("Automation: ") || title.starts_with("Automation approval: ")
}

fn is_workflow_drawer_expanded(drawer_key: &str) -> bool {
    workflow_session_drawer_state()
        .lock()
        .map(|set| set.contains(drawer_key))
        .unwrap_or(false)
}

fn toggle_workflow_drawer_expanded(drawer_key: &str) {
    if let Ok(mut set) = workflow_session_drawer_state().lock()
        && !set.remove(drawer_key)
    {
        set.insert(drawer_key.to_string());
    }
}

fn render_workflow_sessions_drawer_row(
    drawer_key: String,
    count: usize,
    expanded: bool,
    cx: &mut Context<VibexWorkbench>,
) -> AnyElement {
    let toggle_key = drawer_key.clone();
    let label = locale::text("Workflow sessions", "工作流会话", "工作流會話");
    h_flex()
        .id(ElementId::Name(SharedString::from(drawer_key)))
        .w_full()
        .h(px(26.0))
        .px_2()
        .mt_1()
        .gap_1p5()
        .items_center()
        .rounded(px(6.0))
        .cursor_pointer()
        .text_color(cx.theme().muted_foreground)
        .hover(|s| {
            s.bg(cx.theme().sidebar_accent.opacity(0.6))
                .text_color(cx.theme().sidebar_foreground)
        })
        .on_click(cx.listener(move |_, _, _, cx| {
            toggle_workflow_drawer_expanded(&toggle_key);
            cx.notify();
        }))
        .child(
            Icon::new(if expanded {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            })
            .size(px(12.0)),
        )
        .child(
            Icon::default()
                .path("icons/vibex/workflow.svg")
                .size(px(12.5)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(11.5))
                .font_medium()
                .child(label),
        )
        .child(
            div()
                .px_1p5()
                .py(px(0.5))
                .rounded_full()
                .bg(cx.theme().muted.opacity(0.75))
                .text_size(px(10.0))
                .font_semibold()
                .child(count.to_string()),
        )
        .into_any_element()
}

struct SidebarSessionContextMenuSpec {
    workbench: WeakEntity<VibexWorkbench>,
    runtime_id: String,
    session_id: VibexSessionId,
    fork_session_id: VibexSessionId,
    is_focal: bool,
    editable: bool,
    strings: &'static Strings,
    resolved_locale: locale::ResolvedLocale,
    open_in_split_available: bool,
    session_group_membership: Option<String>,
    session_group_candidates: Vec<(String, String)>,
    selection_group_creation: Option<(String, String, Vec<String>)>,
    batch_session_ids: Option<Vec<String>>,
    batch_session_count: usize,
    batch_group_candidates: Vec<(String, String)>,
    batch_has_group_members: bool,
    mutation_pending: bool,
    session_deletion_pending: bool,
    archive_pending: bool,
    fork_disabled: bool,
    auto_continue_enabled: bool,
    auto_continue_paused: bool,
    auto_continue_label: String,
    resume_auto_continue_label: String,
    fork_label: String,
    context_clone_label: String,
    archive_label: String,
    delete_label: String,
    pin_label: &'static str,
}

impl VibexWorkbench {
    pub(in crate::app) fn finish_sidebar_top_nav_drag(
        &mut self,
        dragged: SidebarTopNavItem,
        fallback_target: Option<SidebarTopNavDropTarget>,
        cx: &mut Context<Self>,
    ) {
        self.sidebar_top_nav_dragging_item = None;
        let target = self.sidebar_top_nav_drop_target.take().or(fallback_target);
        if let Some(target) = target {
            let next = SidebarTopNavItem::reorder_item(
                &self.ui_state.sidebar.top_nav_order,
                dragged,
                target.item,
                target.after,
            );
            let current = SidebarTopNavItem::normalize_order(&self.ui_state.sidebar.top_nav_order);
            if next != current {
                self.ui_state.sidebar.top_nav_order = if SidebarTopNavItem::is_default_order(&next)
                {
                    Vec::new()
                } else {
                    next
                };
                self.queue_ui_state();
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn move_sidebar_top_nav_item(
        &mut self,
        item: SidebarTopNavItem,
        action: SidebarTopNavMoveAction,
        cx: &mut Context<Self>,
    ) {
        let visible = self.visible_sidebar_top_nav_items();
        let next = SidebarTopNavItem::move_visible_item(
            &self.ui_state.sidebar.top_nav_order,
            &visible,
            item,
            action,
        );
        let current = SidebarTopNavItem::normalize_order(&self.ui_state.sidebar.top_nav_order);
        if next != current {
            self.ui_state.sidebar.top_nav_order = if SidebarTopNavItem::is_default_order(&next) {
                Vec::new()
            } else {
                next
            };
            self.queue_ui_state();
            cx.notify();
        }
    }

    pub(in crate::app) fn reset_sidebar_top_nav_order(&mut self, cx: &mut Context<Self>) {
        if self.ui_state.sidebar.reset_top_nav_customization() {
            self.queue_ui_state();
            self.publish_sidebar_invalidation();
            cx.notify();
        }
    }

    pub(in crate::app) fn set_repo_hub_sidebar_disabled(
        &mut self,
        disabled: bool,
        cx: &mut Context<Self>,
    ) {
        self.set_sidebar_top_nav_item_hidden(SidebarTopNavItem::RepoHub, disabled, cx);
    }

    pub(in crate::app) fn set_repo_hub_composer_references(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        if self.ui_state.workbench.repo_hub_composer_references == enabled {
            return;
        }
        self.ui_state.workbench.repo_hub_composer_references = enabled;
        self.queue_ui_state();
        cx.notify();
    }

    pub(in crate::app) fn set_repo_hub_git_branch_card(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        if self.ui_state.workbench.repo_hub_git_branch_card == enabled {
            return;
        }
        self.ui_state.workbench.repo_hub_git_branch_card = enabled;
        self.code_workbench.update(cx, |workbench, cx| {
            workbench.set_repo_hub_enabled(enabled, cx);
        });
        self.queue_ui_state();
        cx.notify();
    }

    pub(in crate::app) fn set_repo_hub_default_tab(
        &mut self,
        tab: RepoHubDefaultTab,
        cx: &mut Context<Self>,
    ) {
        if self.ui_state.workbench.repo_hub_default_tab == tab {
            return;
        }
        self.ui_state.workbench.repo_hub_default_tab = tab;
        self.ui_state.workbench.repo_hub.active_tab = None;
        let resolved = repo_hub_tab_from_default(tab);
        self.forge_hub_view.update(cx, |hub, cx| {
            hub.set_default_tab(resolved, cx);
        });
        self.queue_ui_state();
        cx.notify();
    }

    pub(in crate::app) fn set_bot_workspace_enabled(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        if self.ui_state.bot_sidebar.enabled == enabled {
            return;
        }
        self.ui_state.bot_sidebar.enabled = enabled;
        if !enabled {
            if self.bot_shell.bot_mode {
                self.exit_bot_mode(cx);
            } else {
                self.stop_bot_nsh_host(cx);
            }
        }
        self.queue_ui_state();
        self.publish_sidebar_invalidation();
        cx.notify();
    }

    pub(in crate::app) fn set_show_bot_created_worktrees(
        &mut self,
        show: bool,
        cx: &mut Context<Self>,
    ) {
        if self
            .ui_state
            .sidebar
            .organization
            .show_bot_created_worktrees
            == show
        {
            return;
        }
        self.ui_state
            .sidebar
            .organization
            .set_hide_bot_created_worktrees(!show);
        self.queue_ui_state();
        self.publish_sidebar_invalidation();
        cx.notify();
    }

    pub(in crate::app) fn set_bot_show_unread_badge(&mut self, show: bool, cx: &mut Context<Self>) {
        if self.ui_state.bot_sidebar.show_unread_badge == show {
            return;
        }
        self.ui_state.bot_sidebar.show_unread_badge = show;
        self.queue_ui_state();
        cx.notify();
    }

    pub(in crate::app) fn reset_bot_sidebar_organization(&mut self, cx: &mut Context<Self>) {
        let authority = self.ui_state.sidebar.active_authority().to_string();
        self.ui_state.bot_sidebar.switch_authority(&authority);
        let sb = &mut self.ui_state.bot_sidebar;
        let changed = !sb.pinned_keys.is_empty()
            || !sb.groups.is_empty()
            || !sb.bot_group_assignments.is_empty()
            || !sb.bot_tags.is_empty()
            || !sb.bot_order.is_empty()
            || sb.sort_mode != vibex_desktop_model::BotSidebarSortMode::Created
            || sb.topic_sort_mode != vibex_desktop_model::BotTopicSortMode::Created
            || sb.inspector_width.is_some();
        if !changed {
            return;
        }
        let prev_pins = std::mem::take(&mut sb.pinned_keys);
        let prev_groups = std::mem::take(&mut sb.groups);
        sb.bot_group_assignments.clear();
        let prev_tags = std::mem::take(&mut sb.bot_tags);
        sb.bot_order.clear();
        sb.sort_mode = vibex_desktop_model::BotSidebarSortMode::Created;
        sb.topic_sort_mode = vibex_desktop_model::BotTopicSortMode::Created;
        sb.inspector_width = None;
        sb.normalize();
        self.queue_ui_state();
        if self.remote_client.is_some() {
            for key in prev_pins {
                self.enqueue_remote_sidebar_mutation(
                    vibex_core::RemoteSidebarOrganizationMutation::SetBotPinned {
                        key,
                        pinned: false,
                    },
                    cx,
                );
            }
            for group in prev_groups {
                self.enqueue_remote_sidebar_mutation(
                    vibex_core::RemoteSidebarOrganizationMutation::DeleteBotGroup {
                        group_id: group.id,
                    },
                    cx,
                );
            }
            for bot_id in prev_tags.into_keys() {
                self.enqueue_remote_sidebar_mutation(
                    vibex_core::RemoteSidebarOrganizationMutation::SetBotTag { bot_id, tag: None },
                    cx,
                );
            }
        } else {
            self.publish_sidebar_invalidation();
        }
        cx.notify();
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn build_sidebar_top_nav_menu(
        mut menu: PopupMenu,
        item: SidebarTopNavItem,
        label: SharedString,
        visible_index: usize,
        visible_count: usize,
        is_default_order: bool,
        entity: WeakEntity<Self>,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let menu_entity = cx.entity();
        let _ = entity.update(cx, |this, cx| this.begin_sidebar_menu_hover(cx));
        Self::hold_sidebar_hover_preview_for_menu(&menu_entity, &entity, window, cx);
        let at_top = visible_index == 0;
        let at_bottom = visible_index + 1 >= visible_count;

        let up_entity = entity.clone();
        let down_entity = entity.clone();
        let top_entity = entity.clone();
        let bottom_entity = entity.clone();
        let reset_entity = entity.clone();

        menu = menu
            .min_w(px(188.0))
            .max_w(px(240.0))
            .item(PopupMenuItem::label(label))
            .separator()
            .item(
                PopupMenuItem::new(locale::text("Move up", "上移", "上移"))
                    .icon(Icon::new(IconName::ArrowUp))
                    .disabled(at_top)
                    .on_click(move |_, _, cx| {
                        let _ = up_entity.update(cx, |this, cx| {
                            this.move_sidebar_top_nav_item(
                                item,
                                SidebarTopNavMoveAction::MoveUp,
                                cx,
                            )
                        });
                    }),
            )
            .item(
                PopupMenuItem::new(locale::text("Move down", "下移", "下移"))
                    .icon(Icon::new(IconName::ArrowDown))
                    .disabled(at_bottom)
                    .on_click(move |_, _, cx| {
                        let _ = down_entity.update(cx, |this, cx| {
                            this.move_sidebar_top_nav_item(
                                item,
                                SidebarTopNavMoveAction::MoveDown,
                                cx,
                            )
                        });
                    }),
            )
            .item(
                PopupMenuItem::new(locale::text("Move to top", "移至顶部", "移至頂部"))
                    .icon(sidebar_icon("icons/vibex/arrow-to-top.svg"))
                    .disabled(at_top)
                    .on_click(move |_, _, cx| {
                        let _ = top_entity.update(cx, |this, cx| {
                            this.move_sidebar_top_nav_item(
                                item,
                                SidebarTopNavMoveAction::MoveToTop,
                                cx,
                            )
                        });
                    }),
            )
            .item(
                PopupMenuItem::new(locale::text("Move to bottom", "移至底部", "移至底部"))
                    .icon(Icon::new(IconName::ChevronDown))
                    .disabled(at_bottom)
                    .on_click(move |_, _, cx| {
                        let _ = bottom_entity.update(cx, |this, cx| {
                            this.move_sidebar_top_nav_item(
                                item,
                                SidebarTopNavMoveAction::MoveToBottom,
                                cx,
                            )
                        });
                    }),
            )
            .separator()
            .item(
                PopupMenuItem::new(locale::text(
                    "Reset default order",
                    "恢复默认顺序",
                    "還原預設順序",
                ))
                .icon(sidebar_icon("icons/vibex/rotate-ccw.svg"))
                .disabled(is_default_order)
                .on_click(move |_, _, cx| {
                    let _ = reset_entity.update(cx, |this, cx| {
                        this.reset_sidebar_top_nav_order(cx);
                    });
                }),
            );

        let hide_entity = entity.clone();
        let layout_settings_entity = entity;
        menu = menu
            .separator()
            .item(
                PopupMenuItem::new(locale::text(
                    "Hide from sidebar",
                    "从侧栏隐藏",
                    "從側邊欄隱藏",
                ))
                .icon(sidebar_icon("icons/vibex/circle-slash.svg"))
                .on_click(move |_, _, cx| {
                    let _ = hide_entity.update(cx, |this, cx| {
                        this.set_sidebar_top_nav_item_hidden(item, true, cx);
                    });
                }),
            )
            .item(
                PopupMenuItem::new(locale::text("Customize layout", "布局设置", "佈局設定"))
                    .icon(Icon::new(IconName::LayoutDashboard))
                    .on_click(move |_, window, cx| {
                        let _ = layout_settings_entity.update(cx, |this, cx| {
                            this.open_settings_section(
                                vibex_settings_ui::SettingsSection::Layout,
                                window,
                                cx,
                            );
                        });
                    }),
            );

        menu
    }

    pub(in crate::app) fn render_agent_sidebar_top_nav(
        &mut self,
        bot_mode: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (AnyElement, Option<AnyElement>) {
        let layout_style = self.ui_state.sidebar.layout_style;
        if layout_style.is_activity_rail() {
            let has_multi_instances = !self.runtime_registry.runtimes.is_empty();
            let left_pad = self.sidebar_inner_left_pad();
            let top_nav = if has_multi_instances {
                div()
                    .flex_none()
                    .pl(left_pad)
                    .pr_4()
                    .pt_2()
                    .child(self.render_sidebar_instance_switcher(window, cx))
                    .into_any_element()
            } else {
                Empty.into_any_element()
            };
            let mode_tabs = self
                .render_sidebar_instance_tabs_strip_if_active(cx)
                .map(|strip| {
                    div()
                        .flex_none()
                        .w_full()
                        .min_w_0()
                        .child(strip)
                        .into_any_element()
                });
            return (top_nav, mode_tabs);
        }
        if layout_style.is_compact_dock() {
            let top_nav = self.render_compact_sidebar_top_dock(bot_mode, window, cx);
            let instance_tabs_strip = self.render_sidebar_instance_tabs_strip_if_active(cx);
            let has_instance_tabs = instance_tabs_strip.is_some();
            let bot_tabs_visible = self.ui_state.bot_sidebar.enabled;
            let mode_tabs = (has_instance_tabs || bot_tabs_visible).then(|| {
                v_flex()
                    .flex_none()
                    .w_full()
                    .min_w_0()
                    .when_some(instance_tabs_strip, |this, strip| this.child(strip))
                    .when(bot_tabs_visible, |this| {
                        this.child(
                            div()
                                .flex_none()
                                .px_4()
                                .pt(if has_instance_tabs { px(6.0) } else { px(8.0) })
                                .pb_1()
                                .child(self.render_sidebar_mode_tabs(cx)),
                        )
                    })
                    .into_any_element()
            });
            return (top_nav, mode_tabs);
        }
        let strings = self.strings();
        let show_repo_hub = !self
            .ui_state
            .sidebar
            .is_top_nav_item_hidden(SidebarTopNavItem::RepoHub);
        let management_selected = self.ui_state.workbench.active_tab == "management";
        let usage_selected = self.ui_state.workbench.active_tab == "usage";
        let forge_selected = show_repo_hub && self.ui_state.workbench.active_tab == "forge";
        let workflows_selected = self.ui_state.developer.workflows_beta
            && self.ui_state.workbench.active_tab == "workflows";
        let top_action_label = if bot_mode {
            locale::text("New Bot", "新建 Bot", "新建 Bot")
        } else {
            strings.sidebar_new_session
        };
        let nav_owner = cx.entity_id();
        let nav_variant = sidebar_nav_ghost_variant(cx);
        let nav_hover_wash = theme::hover_wash(cx.theme().is_dark());
        let has_drag = cx.has_active_drag();
        if !has_drag {
            self.sidebar_top_nav_drop_target = None;
            self.sidebar_top_nav_dragging_item = None;
        }
        let visible_items = self.visible_sidebar_top_nav_items();
        let visible_count = visible_items.len();
        let is_default_order = self.ui_state.sidebar.is_top_nav_default();
        let active_drop_target = has_drag
            .then_some(self.sidebar_top_nav_drop_target)
            .flatten();
        let active_dragging_item = has_drag
            .then_some(self.sidebar_top_nav_dragging_item)
            .flatten();

        let mut nav_links = v_flex()
            .id("sidebar-top-nav-links")
            .relative()
            .w_full()
            .gap_1()
            .on_hover(motion::hover_track_container_listener(
                nav_owner,
                SIDEBAR_TOP_NAV_HOVER_TRACK,
            ))
            .child(motion::hover_track_backdrop(
                SIDEBAR_TOP_NAV_HOVER_TRACK,
                nav_hover_wash,
                has_drag,
            ))
            .child(self.render_sidebar_instance_switcher(window, cx));

        for (visible_index, item) in visible_items.iter().copied().enumerate() {
            let is_dragging_self = active_dragging_item == Some(item);
            let drop_after = active_drop_target
                .filter(|target| target.item == item)
                .map(|target| target.after);
            let move_visible_order = visible_items.clone();
            let drop_visible_order = visible_items.clone();
            let menu_entity = cx.weak_entity();
            let drag_start_entity = cx.weak_entity();

            let (slot_id, hover_key, icon_hover_key, selected, label, drag_payload, button_el): (
                &'static str,
                &'static str,
                &'static str,
                bool,
                SharedString,
                SidebarTopNavDrag,
                AnyElement,
            ) = match item {
                SidebarTopNavItem::NewSession => {
                    let icon_hover_key = "sidebar-nav-icon:new-session";
                    let label = SharedString::from(top_action_label);
                    let drag = SidebarTopNavDrag {
                        item,
                        label: label.clone(),
                        icon_name: Some(IconName::Plus),
                        icon_path: None,
                    };
                    let btn = button_with_aria_label(
                        Button::new("sidebar-new-session")
                            .small()
                            .custom(nav_variant)
                            .w_full()
                            .h(px(32.0))
                            .justify_start()
                            .rounded(gpui_component::button::ButtonRounded::Size(px(8.0)))
                            .child(
                                div().flex_none().mr_2().child(
                                    crate::animated_icon::AnimatedIcon::for_hover_key(
                                        crate::animated_icon::AnimatedIconKind::Plus,
                                        icon_hover_key,
                                    )
                                    .size(px(14.0)),
                                ),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .line_height(gpui::relative(1.0))
                                    .child(top_action_label),
                            )
                            .child(div().flex_1())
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
                        top_action_label,
                    )
                    .into_any_element();
                    (
                        "sidebar-top-nav-item-new-session",
                        "sidebar-new-session",
                        icon_hover_key,
                        false,
                        label,
                        drag,
                        btn,
                    )
                }
                SidebarTopNavItem::ConfigCenter => {
                    let icon_hover_key = "sidebar-nav-icon:config-center";
                    let label = SharedString::from(strings.sidebar_providers);
                    let drag = SidebarTopNavDrag {
                        item,
                        label: label.clone(),
                        icon_name: None,
                        icon_path: Some("icons/vibex/extensions.svg"),
                    };
                    let btn = button_with_aria_label(
                        Button::new("sidebar-config-center")
                            .small()
                            .custom(nav_variant)
                            .w_full()
                            .h(px(32.0))
                            .justify_start()
                            .rounded(gpui_component::button::ButtonRounded::Size(px(8.0)))
                            .selected(management_selected)
                            .child(
                                div().flex_none().mr_2().child(
                                    crate::animated_icon::AnimatedIcon::for_hover_key(
                                        crate::animated_icon::AnimatedIconKind::Extensions,
                                        icon_hover_key,
                                    )
                                    .size(px(16.0)),
                                ),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .line_height(gpui::relative(1.0))
                                    .child(strings.sidebar_providers),
                            )
                            .child(div().flex_1())
                            .when(
                                self.agent_update_surfaces_enabled()
                                    && self.agent_update.snapshot.actionable_count() > 0,
                                |btn| {
                                    let count = self.agent_update.snapshot.actionable_count();
                                    btn.child(
                                        div()
                                            .px_1p5()
                                            .py(px(1.0))
                                            .rounded_full()
                                            .bg(cx.theme().success.opacity(0.16))
                                            .text_color(cx.theme().success)
                                            .text_size(px(10.5))
                                            .font_semibold()
                                            .child(count.to_string()),
                                    )
                                },
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.open_management(cx))),
                        strings.sidebar_providers,
                    )
                    .into_any_element();
                    (
                        "sidebar-top-nav-item-config-center",
                        "sidebar-config-center",
                        icon_hover_key,
                        management_selected,
                        label,
                        drag,
                        btn,
                    )
                }
                SidebarTopNavItem::UsageStatistics => {
                    let icon_hover_key = "sidebar-nav-icon:usage";
                    let label_text = locale::text("Usage Statistics", "用量统计", "用量統計");
                    let label = SharedString::from(label_text);
                    let drag = SidebarTopNavDrag {
                        item,
                        label: label.clone(),
                        icon_name: None,
                        icon_path: Some("icons/vibex/speedometer.svg"),
                    };
                    let btn = button_with_aria_label(
                        Button::new("sidebar-usage-statistics")
                            .small()
                            .custom(nav_variant)
                            .w_full()
                            .h(px(32.0))
                            .justify_start()
                            .rounded(gpui_component::button::ButtonRounded::Size(px(8.0)))
                            .selected(usage_selected)
                            .child(
                                div().flex_none().mr_2().child(
                                    crate::animated_icon::AnimatedIcon::for_hover_key(
                                        crate::animated_icon::AnimatedIconKind::Speedometer,
                                        icon_hover_key,
                                    )
                                    .size(px(16.0)),
                                ),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .line_height(gpui::relative(1.0))
                                    .child(label_text),
                            )
                            .child(div().flex_1())
                            .on_click(cx.listener(|this, _, _, cx| this.open_usage(None, cx))),
                        label_text,
                    )
                    .into_any_element();
                    (
                        "sidebar-top-nav-item-usage-statistics",
                        "sidebar-usage-statistics",
                        icon_hover_key,
                        usage_selected,
                        label,
                        drag,
                        btn,
                    )
                }
                SidebarTopNavItem::RepoHub => {
                    let icon_hover_key = "sidebar-nav-icon:repo-hub";
                    let label_text = locale::text("Repo Hub", "仓库中心", "倉庫中心");
                    let label = SharedString::from(label_text);
                    let drag = SidebarTopNavDrag {
                        item,
                        label: label.clone(),
                        icon_name: None,
                        icon_path: Some("icons/vibex/git-branch.svg"),
                    };
                    let btn = button_with_aria_label(
                        Button::new("sidebar-repo-hub")
                            .small()
                            .custom(nav_variant)
                            .w_full()
                            .h(px(32.0))
                            .justify_start()
                            .rounded(gpui_component::button::ButtonRounded::Size(px(8.0)))
                            .selected(forge_selected)
                            .child(
                                div().flex_none().mr_2().child(
                                    crate::animated_icon::AnimatedIcon::for_hover_key(
                                        crate::animated_icon::AnimatedIconKind::GitBranch,
                                        icon_hover_key,
                                    )
                                    .size(px(16.0)),
                                ),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .line_height(gpui::relative(1.0))
                                    .child(label_text),
                            )
                            .child(div().flex_1())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open_forge_hub(None, None, false, cx)
                            })),
                        label_text,
                    )
                    .into_any_element();
                    (
                        "sidebar-top-nav-item-repo-hub",
                        "sidebar-repo-hub",
                        icon_hover_key,
                        forge_selected,
                        label,
                        drag,
                        btn,
                    )
                }
                SidebarTopNavItem::Workflows => {
                    let icon_hover_key = "sidebar-nav-icon:workflows";
                    let label_text = locale::text("Workflows", "工作流", "工作流");
                    let label = SharedString::from(label_text);
                    let drag = SidebarTopNavDrag {
                        item,
                        label: label.clone(),
                        icon_name: None,
                        icon_path: Some("icons/vibex/workflow.svg"),
                    };
                    let running_count = self.workflow_running_count;
                    let btn = button_with_aria_label(
                        Button::new("sidebar-workflows")
                            .small()
                            .custom(nav_variant)
                            .w_full()
                            .h(px(32.0))
                            .justify_start()
                            .rounded(gpui_component::button::ButtonRounded::Size(px(8.0)))
                            .selected(workflows_selected)
                            .child(
                                div().flex_none().mr_2().child(
                                    crate::animated_icon::AnimatedIcon::for_hover_key(
                                        crate::animated_icon::AnimatedIconKind::Workflow,
                                        icon_hover_key,
                                    )
                                    .size(px(16.0)),
                                ),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .line_height(gpui::relative(1.0))
                                    .child(label_text),
                            )
                            .child(div().flex_1())
                            .when(running_count > 0, |btn| {
                                btn.child(
                                    div()
                                        .px_1p5()
                                        .py(px(1.0))
                                        .rounded_full()
                                        .bg(cx.theme().primary.opacity(0.16))
                                        .text_color(cx.theme().primary)
                                        .text_size(px(10.5))
                                        .font_semibold()
                                        .child(running_count.to_string()),
                                )
                            })
                            .on_click(cx.listener(|this, _, _, cx| this.open_workflows(cx))),
                        label_text,
                    )
                    .into_any_element();
                    (
                        "sidebar-top-nav-item-workflows",
                        "sidebar-workflows",
                        icon_hover_key,
                        workflows_selected,
                        label,
                        drag,
                        btn,
                    )
                }
            };

            let menu_label = label;
            let track_hover = motion::hover_track_row_listener(
                nav_owner,
                SIDEBAR_TOP_NAV_HOVER_TRACK,
                hover_key,
                selected,
            );
            let icon_hover = motion::hover_listener(nav_owner, icon_hover_key);
            nav_links = nav_links.child(
                div()
                    .id(slot_id)
                    .relative()
                    .w_full()
                    .when(is_dragging_self, |this| this.opacity(0.45))
                    .on_hover(move |hovered, window, cx| {
                        track_hover(hovered, window, cx);
                        icon_hover(hovered, window, cx);
                    })
                    .on_prepaint(motion::hover_track_row_prepaint(
                        SIDEBAR_TOP_NAV_HOVER_TRACK,
                        hover_key,
                        8.0,
                        selected,
                    ))
                    .on_drag(drag_payload, move |drag, _, _, cx| {
                        let _ = drag_start_entity.update(cx, |this, cx| {
                            this.sidebar_top_nav_dragging_item = Some(drag.item);
                            cx.notify();
                        });
                        cx.new(|_| drag.clone())
                    })
                    .on_drag_move(cx.listener(
                        move |this, event: &DragMoveEvent<SidebarTopNavDrag>, _, cx| {
                            if !event.bounds.contains(&event.event.position) {
                                return;
                            }
                            cx.stop_propagation();
                            let drag = event.drag(cx);
                            let prefer_after = event.event.position.y >= event.bounds.center().y;
                            let next = resolve_top_nav_drop_target(
                                &move_visible_order,
                                drag.item,
                                item,
                                prefer_after,
                                true,
                            );
                            this.update_sidebar_top_nav_drop_target(next, cx);
                        },
                    ))
                    .on_drop(cx.listener(move |this, drag: &SidebarTopNavDrag, _, cx| {
                        let fallback = resolve_top_nav_drop_target(
                            &drop_visible_order,
                            drag.item,
                            item,
                            true,
                            true,
                        );
                        this.finish_sidebar_top_nav_drag(drag.item, fallback, cx);
                        cx.stop_propagation();
                    }))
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
                    .when_some(drop_after, |this, after| {
                        this.child(
                            div()
                                .absolute()
                                .left_0()
                                .right_0()
                                .h(px(2.0))
                                .rounded_full()
                                .bg(cx.theme().drag_border)
                                .map(|line| if after { line.bottom_0() } else { line.top_0() }),
                        )
                    })
                    .child(button_el),
            );
        }

        let top_nav = v_flex()
            .flex_none()
            .gap_1()
            .px_4()
            .pt_3()
            .child(nav_links)
            .into_any_element();
        let instance_tabs_strip = self.render_sidebar_instance_tabs_strip_if_active(cx);
        let has_instance_tabs = instance_tabs_strip.is_some();
        let bot_tabs_visible = self.ui_state.bot_sidebar.enabled;
        let mode_tabs = (has_instance_tabs || bot_tabs_visible).then(|| {
            v_flex()
                .flex_none()
                .w_full()
                .min_w_0()
                .when_some(instance_tabs_strip, |this, strip| this.child(strip))
                .when(bot_tabs_visible, |this| {
                    this.child(
                        div()
                            .flex_none()
                            .px_4()
                            .pt(if has_instance_tabs { px(6.0) } else { px(8.0) })
                            .pb_1()
                            .child(self.render_sidebar_mode_tabs(cx)),
                    )
                })
                .into_any_element()
        });
        (top_nav, mode_tabs)
    }

    pub(in crate::app) fn render_agent_sidebar_header(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let bot_mode = self.ui_state.bot_sidebar.enabled && self.bot_shell.bot_mode;
        let (top_nav, mode_tabs) = self.render_agent_sidebar_top_nav(bot_mode, window, cx);
        if bot_mode {
            return v_flex()
                .flex_none()
                .w_full()
                .min_w_0()
                .child(top_nav)
                .children(mode_tabs)
                .into_any_element();
        }
        let strings = self.strings();
        let is_aggregated = !self.runtime_registry.runtimes.is_empty()
            && self.ui_state.sidebar.runtime_scope.is_aggregated();
        let toolbar_target_runtime_id = self.sidebar_toolbar_target_runtime_id();
        let toolbar_target_editable = toolbar_target_runtime_id
            .as_deref()
            .is_some_and(|rt_id| self.sidebar_runtime_is_editable(rt_id));
        let multi_instance_layout = self.ui_state.sidebar.multi_instance_layout;
        let is_grouped_mode = is_aggregated && !multi_instance_layout.is_tabs();
        let batch_runtime_id = self.sidebar_batch_runtime_id();
        let visible_session_ids = if self.sidebar_batch_mode {
            let batch_groups = self.sidebar_filtered_groups_for_runtime(&batch_runtime_id);
            batch_groups
                .iter()
                .flat_map(|group| &group.compact_sessions)
                .map(|session| session.id.as_str().to_string())
                .collect::<BTreeSet<_>>()
        } else {
            BTreeSet::new()
        };
        let all_sessions_selected = self.sidebar_batch_mode
            && !visible_session_ids.is_empty()
            && visible_session_ids
                .iter()
                .all(|session_id| self.sidebar_state.selected_ids.contains(session_id));
        let selected_count = self.sidebar_state.selected_ids.len();
        let group_creation = self.sidebar_group_creation_candidates();
        // The count beside the batch bar describes the rows the column paints:
        // a filter that hides half the runtime must not make "3 selected" read
        // against a total the reader cannot see.
        let total_count = visible_session_ids.len();
        let selected_count_label =
            sidebar_selected_count_label(self.resolved_locale(), selected_count, total_count);
        let batch_instance_label =
            is_aggregated.then(|| self.sidebar_runtime_display_label(&batch_runtime_id));
        let collapse_is_restore = self.sidebar_toolbar_collapse_is_restore();
        let collapse_label = if collapse_is_restore {
            strings.sidebar_restore
        } else {
            strings.sidebar_collapse_all
        };
        let collapse_disabled = !self.sidebar_toolbar_has_collapsible_projects();
        let toolbar_more_entity = cx.weak_entity();
        let session_filter_state = self.sidebar_session_filter;
        let toolbar_sessions_empty = match toolbar_target_runtime_id.as_deref() {
            Some(rt_id) => !self.sidebar_runtime_has_sessions(rt_id),
            None => !self
                .visible_aggregated_runtime_ids()
                .iter()
                .any(|rt_id| self.sidebar_runtime_has_sessions(rt_id)),
        };
        let toolbar_more_state = SidebarToolbarMoreMenuState {
            strings,
            hierarchy_mode: self.ui_state.sidebar.hierarchy_mode,
            batch_mode: self.sidebar_batch_mode,
            sessions_empty: toolbar_sessions_empty,
            import_disabled: self.agent_action_pending || self.sidebar_picker_task.is_some(),
            target_runtime_id: toolbar_target_runtime_id.clone(),
            target_editable: toolbar_target_editable,
            is_grouped_mode,
        };
        let new_project_target_runtime_id = toolbar_target_runtime_id.clone();
        let new_project_disabled = self.agent_action_pending
            || self.sidebar_picker_task.is_some()
            || (is_aggregated && multi_instance_layout.is_tabs() && !toolbar_target_editable);

        let left_pad = self.sidebar_inner_left_pad();

        v_flex()
            .flex_none()
            .w_full()
            .min_w_0()
            .child(top_nav)
            .children(mode_tabs)
            .child(
                h_flex()
                    .min_h(px(24.0))
                    .flex_none()
                    .items_center()
                    .justify_between()
                    .pl(left_pad)
                    .pr_4()
                    .pt_2()
                    .child(
                        div()
                            .text_sm()
                            .font_medium()
                            .text_color(cx.theme().sidebar_foreground.opacity(0.52))
                            .child(strings.sidebar_projects),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1()
                            .child(crate::animated_icon::hover_icon_wrapper(
                                "sidebar-toolbar-icon:more",
                                cx.entity_id(),
                                Button::new("sidebar-toolbar-more")
                                    .small()
                                    .with_variant(sidebar_ghost_variant(cx))
                                    .compact()
                                    .w(px(28.0))
                                    .h(px(28.0))
                                    .p(px(0.0))
                                    .child(
                                        crate::animated_icon::AnimatedIcon::for_hover_key(
                                            crate::animated_icon::AnimatedIconKind::Ellipsis,
                                            "sidebar-toolbar-icon:more",
                                        )
                                        .size(px(14.0)),
                                    )
                                    .tooltip(locale::text("More", "更多", "更多"))
                                    .dropdown_menu(move |menu, window, cx| {
                                        Self::build_sidebar_toolbar_more_menu(
                                            menu,
                                            toolbar_more_entity.clone(),
                                            toolbar_more_state.clone(),
                                            window,
                                            cx,
                                        )
                                    })
                                    .anchor(gpui::Anchor::TopRight),
                            ))
                            .child(
                                // The Provider column puts its filter beside
                                // the section it narrows; the same control
                                // sits in this toolbar row for the same
                                // reason. The surface stays open while rows
                                // are checked, so one pass can narrow by
                                // several postures, and the funnel stays lit
                                // while the column is narrowed so the list
                                // never looks shorter for no reason.
                                crate::animated_icon::hover_icon_wrapper(
                                    "sidebar-toolbar-icon:filter",
                                    cx.entity_id(),
                                    self.render_sidebar_session_filter_popover(
                                        session_filter_state,
                                        cx,
                                    ),
                                ),
                            )
                            .child(crate::animated_icon::hover_icon_wrapper(
                                "sidebar-toolbar-icon:collapse-all",
                                cx.entity_id(),
                                Button::new("sidebar-collapse-all")
                                    .small()
                                    .with_variant(sidebar_ghost_variant(cx))
                                    .compact()
                                    .w(px(28.0))
                                    .h(px(28.0))
                                    .p(px(0.0))
                                    .child({
                                        let kind = if collapse_is_restore {
                                            crate::animated_icon::AnimatedIconKind::ChevronsLeftRight
                                        } else {
                                            crate::animated_icon::AnimatedIconKind::ChevronsRightLeft
                                        };
                                        if collapse_disabled {
                                            crate::animated_icon::AnimatedIcon::new(kind, 0.0)
                                        } else {
                                            crate::animated_icon::AnimatedIcon::for_hover_key(
                                                kind,
                                                "sidebar-toolbar-icon:collapse-all",
                                            )
                                        }
                                        .size(px(14.0))
                                    })
                                    .tooltip(collapse_label)
                                    .disabled(collapse_disabled)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_collapse_all_projects_for_toolbar(cx)
                                    })),
                            ))
                            .child(crate::animated_icon::hover_icon_wrapper(
                                "sidebar-toolbar-icon:locate",
                                cx.entity_id(),
                                Button::new("sidebar-locate-session")
                                    .small()
                                    .with_variant(sidebar_ghost_variant(cx))
                                    .compact()
                                    .w(px(28.0))
                                    .h(px(28.0))
                                    .p(px(0.0))
                                    .child(if cx.reduce_motion() || self.selected_session_id.is_none() {
                                        sidebar_icon("icons/vibex/crosshair.svg").into_any_element()
                                    } else {
                                        crate::animated_icon::AnimatedIcon::for_hover_key(
                                            crate::animated_icon::AnimatedIconKind::Crosshair,
                                            "sidebar-toolbar-icon:locate",
                                        )
                                        .size(px(14.0))
                                        .into_any_element()
                                    })
                                    .tooltip(locale::text(
                                        "Locate Current Session",
                                        "定位当前会话",
                                        "定位目前工作階段",
                                    ))
                                    .disabled(self.selected_session_id.is_none())
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.locate_selected_session(window, cx)
                                    })),
                            ))
                            .when(!is_grouped_mode, |this| {
                                this.child(crate::animated_icon::hover_icon_wrapper(
                                    "sidebar-toolbar-icon:new-project",
                                    cx.entity_id(),
                                    Button::new("sidebar-new-project")
                                        .small()
                                        .with_variant(sidebar_ghost_variant(cx))
                                        .compact()
                                        .w(px(28.0))
                                        .h(px(28.0))
                                        .p(px(0.0))
                                        .child(
                                            if new_project_disabled {
                                                crate::animated_icon::AnimatedIcon::new(
                                                    crate::animated_icon::AnimatedIconKind::Plus,
                                                    0.0,
                                                )
                                            } else {
                                                crate::animated_icon::AnimatedIcon::for_hover_key(
                                                    crate::animated_icon::AnimatedIconKind::Plus,
                                                    "sidebar-toolbar-icon:new-project",
                                                )
                                            }
                                            .size(px(14.0)),
                                        )
                                        .tooltip(strings.sidebar_new_project)
                                        .disabled(new_project_disabled)
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            if let Some(target_rt) =
                                                new_project_target_runtime_id.as_deref()
                                                && !this.is_focal_sidebar_runtime(target_rt)
                                            {
                                                this.open_new_project_on_runtime(
                                                    target_rt.to_string(),
                                                    window,
                                                    cx,
                                                );
                                            } else {
                                                this.open_new_project_session(window, cx);
                                            }
                                        })),
                                ))
                            }),
                    ),
            )
            .when(self.sidebar_batch_mode, |this| {
                let clone_batch_rt = batch_runtime_id.clone();
                this.child(
                    v_flex()
                        .flex_none()
                        .gap_2()
                        .ml(left_pad)
                        .mr_4()
                        .mt_2()
                        .rounded(px(12.0))
                        .border_1()
                        .border_color(cx.theme().sidebar_border.opacity(0.70))
                        .bg(cx.theme().background.opacity(0.35))
                        .p_2()
                        .child(
                            h_flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .text_xs()
                                .font_medium()
                                .text_color(cx.theme().sidebar_foreground.opacity(0.60))
                                .child(
                                    h_flex()
                                        .min_w_0()
                                        .items_center()
                                        .gap_1p5()
                                        .child(selected_count_label.clone())
                                        .when_some(batch_instance_label.clone(), |row, label| {
                                            row.child(
                                                div()
                                                    .max_w(px(92.0))
                                                    .truncate()
                                                    .px_1p5()
                                                    .py(px(1.0))
                                                    .rounded_full()
                                                    .bg(cx.theme().foreground.opacity(0.07))
                                                    .text_size(px(10.5))
                                                    .text_color(
                                                        cx.theme().sidebar_foreground.opacity(0.72),
                                                    )
                                                    .child(label),
                                            )
                                        }),
                                )
                                .child(
                                    h_flex()
                                        .gap_1()
                                        .flex_none()
                                        .child(
                                            Button::new("sidebar-clear-batch")
                                                .xsmall()
                                                .with_variant(sidebar_ghost_variant(cx))
                                                .compact()
                                                .label(strings.sidebar_clear)
                                                .disabled(selected_count == 0)
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.sidebar_state.clear_selection();
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            Button::new("sidebar-exit-batch")
                                                .xsmall()
                                                .with_variant(sidebar_ghost_variant(cx))
                                                .compact()
                                                .icon(IconName::Close)
                                                .tooltip(strings.sidebar_exit_batch)
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.toggle_sidebar_batch_mode(cx)
                                                })),
                                        ),
                                ),
                        )
                        .child(
                            Button::new("sidebar-create-group")
                                .small()
                                .secondary()
                                .w_full()
                                .justify_center()
                                .icon(sidebar_icon("icons/vibex/layers.svg"))
                                .label(strings.sidebar_group_new_from_selection)
                                .disabled(group_creation.is_none())
                                .tooltip(strings.sidebar_group_other_worktree)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.create_session_group_from_selection(window, cx)
                                })),
                        )
                        .when(
                            self.has_clone_target_instances_for_runtime(&clone_batch_rt),
                            |bar| {
                                let selected_strings: Vec<String> =
                                    self.sidebar_state.selected_ids.iter().cloned().collect();
                                let single_project = self
                                    .batch_selection_is_single_project_for_runtime(
                                        &clone_batch_rt,
                                        &selected_strings,
                                    );
                                let selected_vec: Vec<VibexSessionId> = selected_strings
                                    .iter()
                                    .filter_map(|id| VibexSessionId::parse(id.as_str()).ok())
                                    .collect();
                                let clone_rt_for_click = clone_batch_rt.clone();
                                bar.child(
                                    Button::new("sidebar-clone-selected")
                                        .small()
                                        .secondary()
                                        .w_full()
                                        .justify_center()
                                        .icon(sidebar_icon("icons/vibex/monitor.svg"))
                                        .label(locale::text(
                                            "Clone to Instance",
                                            "克隆到实例",
                                            "複製到執行個體",
                                        ))
                                        .disabled(!single_project)
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.open_session_clone_dialog_for_runtime(
                                                clone_rt_for_click.clone(),
                                                session_clone::CloneSourceRequest::Sessions(
                                                    selected_vec.clone(),
                                                ),
                                                window,
                                                cx,
                                            )
                                        })),
                                )
                            },
                        )
                        .child(
                            h_flex()
                                .gap(px(6.0))
                                .child(
                                    Button::new("sidebar-select-all")
                                        .small()
                                        .secondary()
                                        .flex_1()
                                        .justify_center()
                                        .label(if all_sessions_selected {
                                            strings.sidebar_clear
                                        } else {
                                            strings.sidebar_select_all
                                        })
                                        .disabled(visible_session_ids.is_empty())
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.toggle_all_batch_sessions(cx)
                                        })),
                                )
                                .child(
                                    Button::new("sidebar-archive-selected")
                                        .small()
                                        .secondary()
                                        .flex_1()
                                        .justify_center()
                                        .icon(sidebar_icon("icons/vibex/package.svg"))
                                        .label(strings.sidebar_archive_selected)
                                        .disabled(selected_count == 0)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.archive_selected_sessions(cx)
                                        })),
                                ),
                        )
                        .child(
                            Button::new("sidebar-delete-selected")
                                .small()
                                .danger()
                                .w_full()
                                .justify_center()
                                .icon(sidebar_icon("icons/vibex/trash-2.svg"))
                                .label(strings.sidebar_delete_selected)
                                .disabled(selected_count == 0)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.confirm_delete_selected_sessions(window, cx)
                                })),
                        ),
                )
            })
            .into_any_element()
    }

    pub(in crate::app) fn render_sidebar_session_list(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let strings = self.strings();
        let bot_mode = self.ui_state.bot_sidebar.enabled && self.bot_shell.bot_mode;
        let is_aggregated = !bot_mode
            && !self.runtime_registry.runtimes.is_empty()
            && self.ui_state.sidebar.runtime_scope.is_aggregated();
        let multi_instance_layout = self.ui_state.sidebar.multi_instance_layout;

        self.sidebar_visible_session_ids.clear();
        // The selection index answers questions the rows ask while they are
        // painted, so it belongs to this pass: the next one resolves the
        // selection again against whatever changed in between.
        self.sidebar_selection_index = SidebarSelectionIndex::default();
        if self.sidebar_move_selection_is_active() {
            // Pre-populate the selection index and project slices before
            // `SidebarSessionRun::prepaint` builds rows read-only via `&self`.
            self.refresh_sidebar_selection_index();
            let _ = self.sidebar_move_group_creation_candidates();
            let items = self.sidebar_selection_index.effective.clone();
            for item in &items {
                let _ = self.sidebar_selection_slice(item);
            }
        }
        // Folder checkboxes are the one thing this pass needs from the
        // organization tree before any row paints, and only batch mode shows
        // them; every other pass keeps the map empty.
        self.sidebar_folder_batch_ids = if self.sidebar_batch_mode {
            sidebar_folder_batch_ids(&self.ui_state.sidebar.organization, &self.sessions)
        } else {
            BTreeMap::new()
        };
        self.sidebar_folder_batch_ids_by_runtime.clear();
        if self.sidebar_batch_mode {
            let runtime_ids = if is_aggregated {
                self.visible_aggregated_runtime_ids()
            } else {
                vec![self.active_sidebar_runtime_id()]
            };
            for rt_id in runtime_ids {
                if self.sidebar_runtime_uses_focal_live(&rt_id) {
                    continue;
                }
                if let Some(mirror) = self.sidebar_mirrors.get(&rt_id) {
                    let view = self.sidebar_organization_view_for_runtime(&rt_id);
                    let (_, mirror_sessions, _) = mirror.to_projection_inputs();
                    let folder_batches =
                        sidebar_folder_batch_ids(&view.organization, &mirror_sessions);
                    self.sidebar_folder_batch_ids_by_runtime
                        .insert(rt_id, folder_batches);
                }
            }
        }
        let groups = self.sidebar_filtered_groups();
        let filter_narrowed = self.sidebar_session_filter.narrowed();
        let reorder_enabled = !self.sidebar_batch_mode;
        let toolbar_target_runtime_id = self.sidebar_toolbar_target_runtime_id();
        let selected_workspace_id = self
            .ui_state
            .workbench
            .selected_workspace_id
            .clone()
            .or_else(|| {
                self.selected_session()
                    .map(|session| session.workspace_id.as_str().to_string())
            });
        // Ownership pages load in the background, one branch at a time under
        // the row that owns them. The root page has no row here on purpose:
        // these rows are the complete session list already, so a footer pager
        // would page metadata nobody can see rather than more sessions.
        let (aggregated_elements, group_elements) = if is_aggregated {
            let (_, elements) = self.render_aggregated_sidebar_content(
                &groups,
                selected_workspace_id,
                reorder_enabled,
                strings,
                window,
                cx,
            );
            (elements, Vec::new())
        } else {
            let active_id = self.active_sidebar_runtime_id();
            let use_focal_live =
                self.sessions_loaded || self.sidebar_mirrors.get(&active_id).is_none();
            let editable = use_focal_live || self.is_runtime_online(&active_id);
            let rt = self.sidebar_runtime_render_context(&active_id, use_focal_live, editable);
            let single_groups = if use_focal_live {
                groups.clone()
            } else {
                self.sidebar_filtered_groups_for_runtime(&active_id)
            };
            let single_elements = self.render_sidebar_root_children(
                &rt,
                &single_groups,
                None,
                use_focal_live.then_some(selected_workspace_id).flatten(),
                reorder_enabled && rt.editable,
                strings,
                0,
                cx,
            );
            (Vec::new(), single_elements)
        };
        let root_drop_active = toolbar_target_runtime_id.as_deref().is_some_and(|rt_id| {
            self.sidebar_organization_root_drop_active_for_runtime(
                rt_id,
                &SidebarOrganizationScope::Root,
                cx,
            )
        });
        // Only a live drag may light the sidebar up: the flag outlives a drag
        // that ended somewhere the sidebar never heard about.
        let session_group_tab_removal_active =
            cx.has_active_drag() && self.session_group_tab_removal_active;
        let root_menu_entity = cx.weak_entity();

        let list = v_flex()
            .id("sidebar-session-list")
            .size_full()
            // Keep the boundary from the previous project's last
            // worktree/session row to the next project row distinct
            // from the tighter spacing inside one project.
            .gap(px(SIDEBAR_PROJECT_GROUP_GAP))
            .track_scroll(&self.sidebar_scroll)
            .overflow_y_scroll()
            .bg(if root_drop_active {
                cx.theme().sidebar_accent.opacity(0.20)
            } else if session_group_tab_removal_active {
                cx.theme().tokens.drop_target.into()
            } else {
                cx.theme().transparent
            })
            .on_drop(cx.listener(|this, drag: &SidebarProjectDrag, _, cx| {
                this.finish_sidebar_project_drag(&drag.project_id, cx);
                cx.stop_propagation();
            }))
            .on_drop(cx.listener(|this, drag: &SidebarFolderDrag, _, cx| {
                this.finish_sidebar_folder_drag(&drag.folder_id, cx);
                cx.stop_propagation();
            }))
            .on_drop(cx.listener(|this, drag: &SidebarSessionDrag, _, cx| {
                this.finish_sidebar_session_drag(&drag.workspace_id, &drag.session_id, None, cx);
                cx.stop_propagation();
            }))
            .on_drop(cx.listener(|this, drag: &SidebarWorkspaceDrag, _, cx| {
                this.finish_sidebar_workspace_drag(&drag.project_id, &drag.workspace_id, cx);
                cx.stop_propagation();
            }))
            .on_drop(cx.listener(|this, drag: &SidebarGroupDrag, _, cx| {
                this.finish_sidebar_group_drag(&drag.group_id, cx);
                cx.stop_propagation();
            }))
            .on_drag_move(cx.listener(
                |this, event: &DragMoveEvent<SidebarRuntimeSectionDrag>, _, cx| {
                    if !this.ui_state.sidebar.multi_instance_layout.is_tabs()
                        && !event.bounds.contains(&event.event.position)
                        && this.sidebar_runtime_drop_target.is_some()
                    {
                        this.sidebar_runtime_drop_target = None;
                        cx.notify();
                    }
                },
            ))
            .on_drop(
                cx.listener(|this, drag: &SidebarRuntimeSectionDrag, _, cx| {
                    let available_ids = this.all_registered_runtime_ids();
                    this.finish_sidebar_runtime_drag(&drag.runtime_id, &available_ids, None, cx);
                    cx.stop_propagation();
                }),
            )
            // A group pane's tab dragged onto the sidebar leaves
            // the group: the sidebar is the surface the group's
            // members also live on, so dragging a tab out of the
            // workspace and dropping it here is the gesture that
            // takes the session back out.
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<SessionGroupTabDrag>, _, cx| {
                    let inside = event.bounds.contains(&event.event.position);
                    if this.session_group_tab_removal_active != inside {
                        this.session_group_tab_removal_active = inside;
                        cx.notify();
                    }
                }),
            )
            // This acts on the drag's own host, whichever host
            // is in front; see `refuse_cross_host_tab_drop`.
            .on_drop(cx.listener(|this, drag: &SessionGroupTabDrag, _, cx| {
                this.session_group_tab_removal_active = false;
                match drag.host.group_id() {
                    Some(group_id) => {
                        this.remove_session_from_group_from_menu(group_id, &drag.session_id, cx)
                    }
                    // An ad-hoc split's tab leaves the split.
                    None => this.remove_session_from_ad_hoc_split(&drag.session_id, cx),
                }
                cx.stop_propagation();
            }))
            .pl(self.sidebar_inner_left_pad())
            .pr_4()
            .py_3()
            .child(motion::hover_track_rows_prepaint_marker(
                cx.entity_id(),
                SIDEBAR_SESSION_LIST_HOVER_TRACK,
            ))
            .when(!is_aggregated && group_elements.is_empty(), |this| {
                // A narrowed column says so instead of claiming
                // there are no sessions: the reader can see the
                // filter is on, and the empty row is the moment
                // to name it and offer the way back out.
                let empty_text: SharedString = if filter_narrowed {
                    format!(
                        "{} · {}",
                        self.sidebar_session_filter.label(),
                        strings.sidebar_no_matching_sessions
                    )
                    .into()
                } else {
                    strings.sidebar_no_matching_sessions.into()
                };
                this.child(
                    solid_empty_border(
                        EmptyState::new()
                            .flex_none()
                            .items_start()
                            .text_left()
                            .rounded(px(8.0))
                            .border_1()
                            .border_color(cx.theme().sidebar_border.opacity(0.70))
                            .bg(cx.theme().background.opacity(0.30))
                            .p_3(),
                    )
                    .header(
                        EmptyHeader::new().items_start().max_w_full().description(
                            EmptyDescription::new()
                                .text_color(cx.theme().sidebar_foreground.opacity(0.55))
                                .child(empty_text),
                        ),
                    )
                    // The way back out lives inside the row
                    // that reports the narrowing: the reader
                    // clears the filter where the empty list
                    // explains it, not by finding the funnel.
                    .when(filter_narrowed, |this| {
                        this.child(
                            Button::new("sidebar-clear-session-filter")
                                .xsmall()
                                .with_variant(sidebar_ghost_variant(cx))
                                .label(locale::text(
                                    "Show all sessions",
                                    "显示全部会话",
                                    "顯示全部會話",
                                ))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.clear_sidebar_session_filters(cx);
                                })),
                        )
                    }),
                )
            })
            .when(is_aggregated, |this| this.children(aggregated_elements))
            .when(!is_aggregated, |this| this.children(group_elements))
            // Keep root-only drops and the root context menu on a
            // sibling hitbox instead of an ancestor of every row.
            .child(
                div()
                    .id("sidebar-root-drop-target")
                    .w_full()
                    .flex_1()
                    .min_h(px(24.0))
                    .rounded(px(8.0))
                    .bg(if root_drop_active {
                        cx.theme().sidebar_accent.opacity(0.20)
                    } else {
                        cx.theme().transparent
                    })
                    .on_drag_move(cx.listener(
                        |this, event: &DragMoveEvent<SidebarProjectDrag>, _, cx| {
                            if !event.bounds.contains(&event.event.position) {
                                return;
                            }
                            let Some(target_rt) = this.sidebar_toolbar_target_runtime_id() else {
                                return;
                            };
                            let drag = event.drag(cx);
                            if drag.source_runtime_id != target_rt
                                || !this.sidebar_runtime_is_editable(&target_rt)
                            {
                                return;
                            }
                            let items = drag
                                .project_ids
                                .iter()
                                .cloned()
                                .map(SidebarOrganizationItem::Project)
                                .collect();
                            this.set_sidebar_organization_root_drop_target_for_runtime(
                                target_rt,
                                items,
                                SidebarOrganizationScope::Root,
                                cx,
                            );
                        },
                    ))
                    .on_drag_move(cx.listener(
                        |this, event: &DragMoveEvent<SidebarFolderDrag>, _, cx| {
                            if !event.bounds.contains(&event.event.position) {
                                return;
                            }
                            let Some(target_rt) = this.sidebar_toolbar_target_runtime_id() else {
                                return;
                            };
                            let drag = event.drag(cx);
                            if drag.source_runtime_id != target_rt
                                || !this.sidebar_runtime_is_editable(&target_rt)
                            {
                                return;
                            }
                            let folder_id = drag.folder_id.clone();
                            this.set_sidebar_organization_root_drop_target_for_runtime(
                                target_rt,
                                vec![SidebarOrganizationItem::Folder(folder_id)],
                                SidebarOrganizationScope::Root,
                                cx,
                            );
                        },
                    ))
                    .on_drag_move(cx.listener(
                        |this, event: &DragMoveEvent<SidebarSessionDrag>, _, cx| {
                            if !event.bounds.contains(&event.event.position) {
                                return;
                            }
                            let Some(target_rt) = this.sidebar_toolbar_target_runtime_id() else {
                                return;
                            };
                            let drag = event.drag(cx);
                            if drag.source_runtime_id != target_rt
                                || !this.sidebar_runtime_is_editable(&target_rt)
                            {
                                return;
                            }
                            let items = drag
                                .session_ids
                                .iter()
                                .cloned()
                                .map(SidebarOrganizationItem::Session)
                                .collect();
                            this.set_sidebar_organization_root_drop_target_for_runtime(
                                target_rt,
                                items,
                                SidebarOrganizationScope::Root,
                                cx,
                            );
                        },
                    ))
                    .when(is_aggregated && !multi_instance_layout.is_tabs(), |this| {
                        this.on_drag_move(cx.listener(
                            |this, event: &DragMoveEvent<SidebarRuntimeSectionDrag>, _, cx| {
                                if !event.bounds.contains(&event.event.position) {
                                    return;
                                }
                                cx.stop_propagation();
                                let visible_ids = this.visible_aggregated_runtime_ids();
                                let Some(last_rt_id) = visible_ids.last() else {
                                    return;
                                };
                                let drag = event.drag(cx);
                                let next = resolve_runtime_drop_target(
                                    &visible_ids,
                                    &drag.runtime_id,
                                    last_rt_id,
                                    true,
                                    false,
                                );
                                this.update_sidebar_runtime_drop_target(next, cx);
                            },
                        ))
                    })
                    .context_menu(move |menu, window, cx| {
                        Self::build_sidebar_root_menu(menu, root_menu_entity.clone(), window, cx)
                    }),
            );

        div()
            .id("sidebar-session-list-viewport")
            .relative()
            .size_full()
            .overflow_hidden()
            .on_hover(motion::hover_track_container_listener(
                cx.entity_id(),
                SIDEBAR_SESSION_LIST_HOVER_TRACK,
            ))
            .child(list)
            .into_any_element()
    }

    pub(in crate::app) fn build_sidebar_toolbar_more_menu(
        menu: PopupMenu,
        entity: WeakEntity<Self>,
        state: SidebarToolbarMoreMenuState,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let menu_entity = cx.entity();
        let _ = entity.update(cx, |this, cx| this.begin_sidebar_menu_hover(cx));
        Self::hold_sidebar_hover_preview_for_menu(&menu_entity, &entity, window, cx);
        let new_folder_entity = entity.clone();
        let hierarchy_entity = entity.clone();
        let batch_entity = entity.clone();
        let archived_entity = entity.clone();
        let port_entity = entity.clone();
        let port_available = entity
            .upgrade()
            .map(|this| this.read_with(cx, |this, _| this.has_project_port_sources()))
            .unwrap_or(false);
        let import_entity = entity;
        let hierarchy_label = if state.hierarchy_mode == SidebarHierarchyMode::Detailed {
            locale::text("Switch to session view", "切换为会话视图", "切換為會話視圖")
        } else {
            locale::text(
                "Switch to workspace view",
                "切换为工作区视图",
                "切換為工作區視圖",
            )
        };
        let new_folder_runtime_id = state.target_runtime_id.clone();
        let batch_runtime_id = state.target_runtime_id;

        menu.when(!state.is_grouped_mode, |menu| {
            menu.item(
                PopupMenuItem::new(locale::text("New Folder", "新建文件夹", "新建資料夾"))
                    .icon(sidebar_icon("icons/vibex/folder-plus.svg"))
                    .disabled(
                        state.batch_mode
                            || !state.target_editable
                            || new_folder_runtime_id.is_none(),
                    )
                    .on_click(move |_, window, cx| {
                        let Some(runtime_id) = new_folder_runtime_id.clone() else {
                            return;
                        };
                        let _ = new_folder_entity.update(cx, |this, cx| {
                            if this.sidebar_runtime_uses_focal_live(&runtime_id) {
                                this.create_sidebar_folder(None, None, None, window, cx)
                            } else {
                                this.create_sidebar_folder_for_runtime(
                                    &runtime_id,
                                    None,
                                    None,
                                    None,
                                    window,
                                    cx,
                                )
                            }
                        });
                    }),
            )
        })
        .item(
            PopupMenuItem::new(hierarchy_label)
                .icon(IconName::Folder)
                .on_click(move |_, _, cx| {
                    let _ = hierarchy_entity
                        .update(cx, |this, cx| this.toggle_sidebar_hierarchy_mode(cx));
                }),
        )
        .when(!state.is_grouped_mode || state.batch_mode, |menu| {
            menu.item(
                PopupMenuItem::new(if state.batch_mode {
                    state.strings.sidebar_exit_batch
                } else {
                    state.strings.sidebar_batch
                })
                .icon(sidebar_icon("icons/vibex/list-checks.svg"))
                .checked(state.batch_mode)
                .disabled(!state.batch_mode && (!state.target_editable || state.sessions_empty))
                .on_click(move |_, _, cx| {
                    let _ = batch_entity.update(cx, |this, cx| {
                        if this.sidebar_batch_mode {
                            this.toggle_sidebar_batch_mode(cx);
                        } else if let Some(runtime_id) = batch_runtime_id.as_deref() {
                            this.toggle_sidebar_batch_mode_for_runtime(runtime_id, cx);
                        } else {
                            this.toggle_sidebar_batch_mode(cx);
                        }
                    });
                }),
            )
        })
        .separator()
        .item(
            PopupMenuItem::new(state.strings.sidebar_import_sessions)
                .icon(sidebar_icon("icons/vibex/import.svg"))
                .disabled(state.import_disabled)
                .on_click(move |_, window, cx| {
                    let _ = import_entity.update(cx, |this, cx| {
                        this.open_local_history_import_dialog(None, None, window, cx)
                    });
                }),
        )
        .when(port_available, |menu| {
            menu.item(
                PopupMenuItem::new(locale::text(
                    "Import Project from Another Machine",
                    "从其他设备导入项目",
                    "從其他裝置匯入專案",
                ))
                .icon(sidebar_icon("icons/vibex/monitor.svg"))
                .on_click(move |_, window, cx| {
                    let _ = port_entity.update(cx, |this, cx| {
                        this.open_project_port_dialog(None, window, cx)
                    });
                }),
            )
        })
        .item(
            PopupMenuItem::new(locale::text(
                "Archived sessions",
                "已归档会话",
                "已封存會話",
            ))
            .icon(sidebar_icon("icons/vibex/package.svg"))
            .on_click(move |_, window, cx| {
                let _ = archived_entity.update(cx, |this, cx| {
                    this.open_archived_sessions_settings(window, cx)
                });
            }),
        )
    }

    pub(in crate::app) fn build_sidebar_project_menu(
        menu: PopupMenu,
        target: SidebarProjectMenuTarget,
        strings: &'static Strings,
        entity: WeakEntity<Self>,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let menu_entity = cx.entity();
        let _ = entity.update(cx, |this, cx| this.begin_sidebar_menu_hover(cx));
        Self::hold_sidebar_hover_preview_for_menu(&menu_entity, &entity, window, cx);
        Self::bind_sidebar_context_menu_target_for_runtime(
            &menu_entity,
            target.runtime_id.clone(),
            SidebarContextMenuTarget::Project(target.project_id.to_string()),
            &entity,
            window,
            cx,
        );
        let runtime_id = target.runtime_id;
        let is_focal = target.is_focal;
        let editable = target.editable;
        let rename_entity = entity.clone();
        let appearance_entity = entity.clone();
        let auto_continue_entity = entity.clone();
        let new_folder_entity = entity.clone();
        let new_session_entity = entity.clone();
        let focus_entity = entity.clone();
        let import_entity = entity.clone();
        let clone_entity = entity.clone();
        let has_clone_targets = is_focal
            && entity
                .upgrade()
                .map(|this| this.read_with(cx, |this, _| this.has_clone_target_instances()))
                .unwrap_or(false);
        let port_entity = entity.clone();
        // The dialog ports from the focused runtime, so only offer it on that runtime's menu.
        let can_port_here = is_focal
            && entity
                .upgrade()
                .map(|this| this.read_with(cx, |this, _| this.can_port_active_project_here()))
                .unwrap_or(false);
        let port_project_id = target.project_id.clone();
        let delete_entity = entity;
        let rename_rt = runtime_id.clone();
        let appearance_rt = runtime_id.clone();
        let auto_continue_rt = runtime_id.clone();
        let new_folder_rt = runtime_id.clone();
        let new_session_rt = runtime_id.clone();
        let focus_rt = runtime_id.clone();
        let delete_rt = runtime_id;
        let rename_project_id = target.project_id.clone();
        let appearance_project_id = target.project_id.clone();
        let auto_continue_project_id = target.project_id.clone();
        let new_folder_project_id = target.project_id.clone();
        let new_session_project_id = target.project_id.clone();
        let import_workspace = target.import_workspace.clone();
        let import_project_name = target.project_search_name.clone();
        let clone_project_id = target.project_id.clone();
        let delete_project_id = target.project_id;
        let delete_project_name = target.project_name.clone();
        let auto_continue_enabled = target.auto_continue_enabled;
        let auto_continue_label = locale::text("Auto continue", "自动继续", "自動繼續");

        menu.item(PopupMenuItem::label(target.project_name))
            .separator()
            .when(!is_focal && editable, |menu| {
                menu.item(
                    PopupMenuItem::new(locale::text("New Session", "新建会话", "新增會話"))
                        .icon(Icon::new(IconName::Plus))
                        .on_click(move |_, window, cx| {
                            let _ = new_session_entity.update(cx, |this, cx| {
                                this.open_new_session_on_runtime_project(
                                    new_session_rt.clone(),
                                    new_session_project_id.clone(),
                                    window,
                                    cx,
                                )
                            });
                        }),
                )
                .item(
                    PopupMenuItem::new(locale::text(
                        "Focus This Instance",
                        "切换到此实例",
                        "切換到此執行個體",
                    ))
                    .icon(sidebar_icon("icons/vibex/monitor.svg"))
                    .on_click(move |_, _, cx| {
                        let _ = focus_entity.update(cx, |this, cx| {
                            this.switch_to_runtime(focus_rt.clone(), cx);
                        });
                    }),
                )
                .separator()
            })
            .item(
                PopupMenuItem::new(strings.sidebar_rename)
                    .icon(sidebar_icon("icons/vibex/pencil.svg"))
                    .disabled(!editable)
                    .on_click(move |_, window, cx| {
                        let _ = rename_entity.update(cx, |this, cx| {
                            if is_focal {
                                this.begin_sidebar_project_rename(
                                    rename_project_id.clone(),
                                    window,
                                    cx,
                                )
                            } else {
                                this.begin_sidebar_project_rename_for_runtime(
                                    rename_rt.clone(),
                                    rename_project_id.clone(),
                                    window,
                                    cx,
                                )
                            }
                        });
                    }),
            )
            .item(
                PopupMenuItem::new(locale::text("Customize Logo", "自定义图标", "自訂圖示"))
                    .icon(sidebar_icon("icons/vibex/sparkles.svg"))
                    .disabled(!editable)
                    .on_click(move |_, _, cx| {
                        let _ = appearance_entity.update(cx, |this, cx| {
                            this.set_sidebar_project_appearance_popover_for_runtime(
                                Some(appearance_rt.clone()),
                                Some(appearance_project_id.as_str().to_string()),
                                cx,
                            )
                        });
                    }),
            )
            .item(
                PopupMenuItem::new(locale::text("New Folder", "新建文件夹", "新建資料夾"))
                    .icon(sidebar_icon("icons/vibex/folder-plus.svg"))
                    .disabled(!editable)
                    .on_click(move |_, window, cx| {
                        let _ = new_folder_entity.update(cx, |this, cx| {
                            if is_focal {
                                this.create_sidebar_folder(
                                    Some(new_folder_project_id.as_str().to_string()),
                                    None,
                                    None,
                                    window,
                                    cx,
                                )
                            } else {
                                this.create_sidebar_folder_for_runtime(
                                    &new_folder_rt,
                                    Some(new_folder_project_id.as_str().to_string()),
                                    None,
                                    None,
                                    window,
                                    cx,
                                )
                            }
                        });
                    }),
            )
            .separator()
            .item(
                PopupMenuItem::new(auto_continue_label)
                    .checked(auto_continue_enabled)
                    .disabled(!editable)
                    .on_click(move |_, _, cx| {
                        let _ = auto_continue_entity.update(cx, |this, cx| {
                            if is_focal {
                                this.set_project_auto_continue_enabled(
                                    auto_continue_project_id.clone(),
                                    !auto_continue_enabled,
                                    cx,
                                )
                            } else {
                                this.set_project_auto_continue_enabled_for_runtime(
                                    &auto_continue_rt,
                                    auto_continue_project_id.clone(),
                                    !auto_continue_enabled,
                                    cx,
                                )
                            }
                        });
                    }),
            )
            .separator()
            .when(is_focal, |menu| {
                menu.item(
                    PopupMenuItem::new(strings.sidebar_import_sessions)
                        .icon(sidebar_icon("icons/vibex/import.svg"))
                        .on_click(move |_, window, cx| {
                            let _ = import_entity.update(cx, |this, cx| {
                                this.open_local_history_import_dialog(
                                    Some(import_workspace.clone()),
                                    Some(import_project_name.clone()),
                                    window,
                                    cx,
                                )
                            });
                        }),
                )
            })
            .when(has_clone_targets, |menu| {
                menu.item(
                    PopupMenuItem::new(locale::text(
                        "Clone Project to Instance",
                        "克隆项目到实例",
                        "複製專案到執行個體",
                    ))
                    .icon(sidebar_icon("icons/vibex/monitor.svg"))
                    .on_click(move |_, window, cx| {
                        let _ = clone_entity.update(cx, |this, cx| {
                            this.open_session_clone_dialog(
                                session_clone::CloneSourceRequest::Project(
                                    clone_project_id.clone(),
                                ),
                                window,
                                cx,
                            )
                        });
                    }),
                )
            })
            .when(can_port_here, |menu| {
                menu.item(
                    PopupMenuItem::new(locale::text(
                        "Import to This Machine",
                        "导入到本机",
                        "匯入到本機",
                    ))
                    .icon(sidebar_icon("icons/vibex/import.svg"))
                    .on_click(move |_, window, cx| {
                        let _ = port_entity.update(cx, |this, cx| {
                            this.open_project_port_dialog(Some(port_project_id.clone()), window, cx)
                        });
                    }),
                )
            })
            .item(
                PopupMenuItem::new(strings.sidebar_delete_project)
                    .icon(sidebar_icon("icons/vibex/trash-2.svg"))
                    .disabled(!editable)
                    .on_click(move |_, window, cx| {
                        let _ = delete_entity.update(cx, |this, cx| {
                            if is_focal {
                                this.confirm_delete_project(
                                    delete_project_id.clone(),
                                    delete_project_name.clone(),
                                    window,
                                    cx,
                                )
                            } else {
                                this.confirm_delete_project_for_runtime(
                                    delete_rt.clone(),
                                    delete_project_id.clone(),
                                    delete_project_name.clone(),
                                    window,
                                    cx,
                                )
                            }
                        });
                    }),
            )
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn build_sidebar_workspace_menu(
        menu: PopupMenu,
        runtime_id: String,
        is_focal: bool,
        editable: bool,
        project_id: ProjectId,
        workspace_id: vibex_core::WorkspaceId,
        branch: String,
        entity: WeakEntity<Self>,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let menu_entity = cx.entity();
        let _ = entity.update(cx, |this, cx| this.begin_sidebar_menu_hover(cx));
        Self::hold_sidebar_hover_preview_for_menu(&menu_entity, &entity, window, cx);
        let new_folder_entity = entity;
        menu.item(PopupMenuItem::label(branch)).separator().item(
            PopupMenuItem::new(locale::text(
                "New Folder in this Worktree",
                "在此 Worktree 新建文件夹",
                "在此 Worktree 新增資料夾",
            ))
            .icon(sidebar_icon("icons/vibex/folder-plus.svg"))
            .disabled(!editable)
            .on_click(move |_, window, cx| {
                let _ = new_folder_entity.update(cx, |this, cx| {
                    if is_focal {
                        this.create_sidebar_folder(
                            Some(project_id.as_str().to_string()),
                            Some(workspace_id.as_str().to_string()),
                            None,
                            window,
                            cx,
                        )
                    } else {
                        this.create_sidebar_folder_for_runtime(
                            &runtime_id,
                            Some(project_id.as_str().to_string()),
                            Some(workspace_id.as_str().to_string()),
                            None,
                            window,
                            cx,
                        )
                    }
                });
            }),
        )
    }

    pub(in crate::app) fn build_sidebar_root_menu(
        menu: PopupMenu,
        entity: WeakEntity<Self>,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let menu_entity = cx.entity();
        let _ = entity.update(cx, |this, cx| this.begin_sidebar_menu_hover(cx));
        Self::hold_sidebar_hover_preview_for_menu(&menu_entity, &entity, window, cx);
        let (target_runtime_id, target_editable, batch_mode) = entity
            .upgrade()
            .map(|this| {
                this.read_with(cx, |this, _| {
                    let target_runtime_id = this.sidebar_toolbar_target_runtime_id();
                    let target_editable = target_runtime_id
                        .as_deref()
                        .is_some_and(|rt_id| this.sidebar_runtime_is_editable(rt_id));
                    (target_runtime_id, target_editable, this.sidebar_batch_mode)
                })
            })
            .unwrap_or((None, false, false));
        menu.item(
            PopupMenuItem::new(locale::text("New Folder", "新建文件夹", "新建資料夾"))
                .icon(sidebar_icon("icons/vibex/folder-plus.svg"))
                .disabled(batch_mode || !target_editable || target_runtime_id.is_none())
                .on_click(move |_, window, cx| {
                    let Some(runtime_id) = target_runtime_id.clone() else {
                        return;
                    };
                    let _ = entity.update(cx, |this, cx| {
                        if this.sidebar_runtime_uses_focal_live(&runtime_id) {
                            this.create_sidebar_folder(None, None, None, window, cx)
                        } else {
                            this.create_sidebar_folder_for_runtime(
                                &runtime_id,
                                None,
                                None,
                                None,
                                window,
                                cx,
                            )
                        }
                    });
                }),
        )
    }

    pub(in crate::app) fn build_sidebar_folder_menu(
        menu: PopupMenu,
        target: SidebarFolderMenuTarget,
        entity: WeakEntity<Self>,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let SidebarFolderMenuTarget {
            runtime_id,
            is_focal,
            editable,
            folder_id,
            folder_name,
            project_id,
            workspace_id,
            auto_archive_after_days,
        } = target;
        let menu_entity = cx.entity();
        let _ = entity.update(cx, |this, cx| this.begin_sidebar_menu_hover(cx));
        Self::hold_sidebar_hover_preview_for_menu(&menu_entity, &entity, window, cx);
        Self::bind_sidebar_context_menu_target_for_runtime(
            &menu_entity,
            runtime_id.clone(),
            SidebarContextMenuTarget::Folder(folder_id.clone()),
            &entity,
            window,
            cx,
        );
        let new_folder_entity = entity.clone();
        let rename_entity = entity.clone();
        let archive_entity = entity.clone();
        let archive_now_entity = entity.clone();
        let clone_entity = entity.clone();
        let has_clone_targets = is_focal
            && entity
                .upgrade()
                .map(|this| this.read_with(cx, |this, _| this.has_clone_target_instances()))
                .unwrap_or(false);
        let delete_entity = entity;
        let new_folder_rt = runtime_id.clone();
        let rename_rt = runtime_id.clone();
        let archive_rt = runtime_id.clone();
        let archive_now_rt = runtime_id.clone();
        let delete_rt = runtime_id;
        let child_parent_id = folder_id.clone();
        let rename_folder_id = folder_id.clone();
        let archive_folder_id = folder_id.clone();
        let archive_now_folder_id = folder_id.clone();
        let clone_folder_id = folder_id.clone();
        let delete_folder_id = folder_id;
        let project_id_for_child = project_id.clone();
        let workspace_id_for_child = workspace_id.clone();
        let has_project_scope = project_id.is_some();
        let resolved_locale = locale::current_locale();
        let mut menu = menu
            .item(PopupMenuItem::label(folder_name))
            .separator()
            .item(
                PopupMenuItem::new(locale::text("New Folder", "新建文件夹", "新建資料夾"))
                    .icon(sidebar_icon("icons/vibex/folder-plus.svg"))
                    .disabled(!editable)
                    .on_click(move |_, window, cx| {
                        let _ = new_folder_entity.update(cx, |this, cx| {
                            if is_focal {
                                this.create_sidebar_folder(
                                    project_id_for_child.clone(),
                                    workspace_id_for_child.clone(),
                                    Some(child_parent_id.clone()),
                                    window,
                                    cx,
                                )
                            } else {
                                this.create_sidebar_folder_for_runtime(
                                    &new_folder_rt,
                                    project_id_for_child.clone(),
                                    workspace_id_for_child.clone(),
                                    Some(child_parent_id.clone()),
                                    window,
                                    cx,
                                )
                            }
                        });
                    }),
            );
        if has_project_scope && editable {
            menu = menu.submenu_with_icon(
                Some(Icon::new(IconName::Settings2)),
                locale::text("Advanced properties", "高级属性", "進階屬性"),
                window,
                cx,
                move |mut submenu, window, cx| {
                    let archive_entity = archive_entity.clone();
                    let archive_folder_id = archive_folder_id.clone();
                    let archive_rt = archive_rt.clone();
                    submenu = submenu.submenu_with_icon(
                        None,
                        locale::text("Scheduled archive", "定时归档", "定時封存"),
                        window,
                        cx,
                        move |mut archive_submenu, _, _| {
                            let off_entity = archive_entity.clone();
                            let off_folder_id = archive_folder_id.clone();
                            let off_rt = archive_rt.clone();
                            archive_submenu = archive_submenu.item(
                                PopupMenuItem::new(locale::text("Off", "关闭", "關閉"))
                                    .checked(auto_archive_after_days.is_none())
                                    .on_click(move |_, _, cx| {
                                        let _ = off_entity.update(cx, |this, cx| {
                                            if is_focal {
                                                this.set_sidebar_folder_auto_archive_after_days(
                                                    &off_folder_id,
                                                    None,
                                                    cx,
                                                )
                                            } else {
                                                this.set_sidebar_folder_auto_archive_after_days_for_runtime(
                                                    &off_rt,
                                                    &off_folder_id,
                                                    None,
                                                    cx,
                                                )
                                            }
                                        });
                                    }),
                            );
                            for days in 1..=SIDEBAR_AUTO_ARCHIVE_MAX_DAYS {
                                let entity = archive_entity.clone();
                                let folder_id = archive_folder_id.clone();
                                let day_rt = archive_rt.clone();
                                archive_submenu = archive_submenu.item(
                                    PopupMenuItem::new(sidebar_auto_archive_days_label(
                                        days,
                                        resolved_locale,
                                    ))
                                    .checked(auto_archive_after_days == Some(days))
                                    .on_click(
                                        move |_, _, cx| {
                                            let _ = entity.update(cx, |this, cx| {
                                                if is_focal {
                                                    this.set_sidebar_folder_auto_archive_after_days(
                                                        &folder_id,
                                                        Some(days),
                                                        cx,
                                                    )
                                                } else {
                                                    this.set_sidebar_folder_auto_archive_after_days_for_runtime(
                                                        &day_rt,
                                                        &folder_id,
                                                        Some(days),
                                                        cx,
                                                    )
                                                }
                                            });
                                        },
                                    ),
                                );
                            }
                            archive_submenu
                        },
                    );
                    submenu
                },
            );
            menu = menu.separator();
        }
        menu.item(
            PopupMenuItem::new(locale::text("Rename", "重命名", "重新命名"))
                .icon(sidebar_icon("icons/vibex/pencil.svg"))
                .disabled(!editable)
                .on_click(move |_, window, cx| {
                    let _ = rename_entity.update(cx, |this, cx| {
                        if is_focal {
                            this.begin_sidebar_folder_rename(rename_folder_id.clone(), window, cx)
                        } else {
                            this.begin_sidebar_folder_rename_for_runtime(
                                rename_rt.clone(),
                                rename_folder_id.clone(),
                                window,
                                cx,
                            )
                        }
                    });
                }),
        )
        .when(has_clone_targets, |menu| {
            menu.item(
                PopupMenuItem::new(locale::text(
                    "Clone Folder to Instance",
                    "克隆文件夹到实例",
                    "複製資料夾到執行個體",
                ))
                .icon(sidebar_icon("icons/vibex/monitor.svg"))
                .disabled(!has_project_scope)
                .on_click(move |_, window, cx| {
                    let _ = clone_entity.update(cx, |this, cx| {
                        this.open_session_clone_dialog(
                            session_clone::CloneSourceRequest::Folder(clone_folder_id.clone()),
                            window,
                            cx,
                        )
                    });
                }),
            )
        })
        .when(has_project_scope, |menu| {
            menu.item(
                PopupMenuItem::new(locale::text("Archive Folder", "归档文件夹", "封存資料夾"))
                    .icon(sidebar_icon("icons/vibex/package.svg"))
                    .disabled(!editable)
                    .on_click(move |_, _, cx| {
                        let _ = archive_now_entity.update(cx, |this, cx| {
                            if is_focal {
                                this.archive_sidebar_folder(&archive_now_folder_id, cx)
                            } else {
                                this.archive_sidebar_folder_for_runtime(
                                    &archive_now_rt,
                                    &archive_now_folder_id,
                                    cx,
                                )
                            }
                        });
                    }),
            )
        })
        .item(
            PopupMenuItem::new(locale::text("Delete Folder", "删除文件夹", "刪除資料夾"))
                .icon(sidebar_icon("icons/vibex/trash-2.svg"))
                .disabled(!editable)
                .on_click(move |_, window, cx| {
                    let _ = delete_entity.update(cx, |this, cx| {
                        if is_focal {
                            this.confirm_delete_sidebar_folder(delete_folder_id.clone(), window, cx)
                        } else {
                            this.confirm_delete_sidebar_folder_for_runtime(
                                delete_rt.clone(),
                                delete_folder_id.clone(),
                                window,
                                cx,
                            )
                        }
                    });
                }),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn render_sidebar_root_children(
        &mut self,
        rt: &Rc<SidebarRuntimeRenderContext>,
        groups: &Rc<Vec<SidebarProjectProjection>>,
        parent_folder_id: Option<String>,
        selected_workspace_id: Option<String>,
        reorder_enabled: bool,
        strings: &'static Strings,
        depth: usize,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if depth > 32 {
            return Vec::new();
        }
        let project_ids = groups
            .iter()
            .map(|group| group.project.id.as_str().to_string())
            .collect::<Vec<_>>();
        let mut items = sidebar_root_items(
            &rt.org_view.organization,
            &project_ids,
            parent_folder_id.as_deref(),
        );
        if let Some(drag) = self.sidebar_project_drag_state.as_ref().filter(|drag| {
            drag.runtime_id == rt.runtime_id && drag.flat_preview_enabled && cx.has_active_drag()
        }) {
            let preview_items = drag
                .preview_ids
                .iter()
                .cloned()
                .map(SidebarOrganizationItem::Project)
                .collect::<Vec<_>>();
            items = sidebar_organization_items_with_drag_preview(&items, &preview_items);
        }
        let mut elements = Vec::with_capacity(items.len());
        for item in items {
            match item {
                SidebarOrganizationItem::Project(project_id) => {
                    // The projection is cached behind this `Rc`, so a project is
                    // rendered in place: copying it would copy every session it
                    // owns on every frame.
                    let Some(project_index) = groups
                        .iter()
                        .position(|group| group.project.id.as_str() == project_id)
                    else {
                        continue;
                    };
                    let active = rt.is_focal
                        && groups[project_index].workspaces.iter().any(|workspace| {
                            sidebar_project_is_active(
                                selected_workspace_id.as_deref(),
                                workspace.workspace.id.as_str(),
                                self.selected_session_id.is_some(),
                            )
                        });
                    elements.push(self.render_sidebar_project(
                        rt,
                        groups,
                        project_index,
                        active,
                        reorder_enabled,
                        strings,
                        cx,
                    ));
                }
                SidebarOrganizationItem::Folder(folder_id) => {
                    let collapsed = rt
                        .org_view
                        .organization
                        .collapsed_folder_ids
                        .contains(&folder_id);
                    let children = if collapsed {
                        Vec::new()
                    } else {
                        self.render_sidebar_root_children(
                            rt,
                            groups,
                            Some(folder_id.clone()),
                            selected_workspace_id.clone(),
                            reorder_enabled,
                            strings,
                            depth + 1,
                            cx,
                        )
                    };
                    elements.push(self.render_sidebar_folder(
                        rt,
                        folder_id,
                        None,
                        children,
                        reorder_enabled,
                        cx,
                    ));
                }
                // A group is project-scoped, so the root column never holds one.
                SidebarOrganizationItem::Session(_) | SidebarOrganizationItem::Group(_) => {}
            }
        }
        elements
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn render_sidebar_project_children(
        &mut self,
        rt: &Rc<SidebarRuntimeRenderContext>,
        groups: &Rc<Vec<SidebarProjectProjection>>,
        project_index: usize,
        parent_folder_id: Option<String>,
        include_root_sessions: bool,
        legacy_project_folders_only: bool,
        reorder_enabled: bool,
        strings: &'static Strings,
        depth: usize,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let group = &groups[project_index];
        let project_id = group.project.id.as_str().to_string();
        let session_ids = group
            .compact_sessions
            .iter()
            .map(|session| session.id.as_str().to_string())
            .collect::<Vec<_>>();
        let group_ids = legacy_project_folders_only.then(|| rt.group_ids_for_project(&project_id));
        // Rows resolve their session by index, so the band never rescans the
        // project's sessions once per row or per nested folder.
        let session_indices = group
            .compact_sessions
            .iter()
            .enumerate()
            .map(|(index, session)| (session.id.as_str(), index))
            .collect::<HashMap<_, _>>();
        let rename_target = self
            .sidebar_renaming_session_id_for_runtime(&rt.runtime_id)
            .map(str::to_string);
        let selected_session = rt
            .is_focal
            .then(|| {
                self.selected_session_id
                    .as_ref()
                    .map(|id| id.as_str().to_string())
            })
            .flatten();
        self.render_sidebar_project_children_inner(
            rt,
            groups,
            project_index,
            &project_id,
            &session_ids,
            &session_indices,
            group_ids.as_deref(),
            rename_target.as_deref(),
            selected_session.as_deref(),
            parent_folder_id,
            include_root_sessions,
            legacy_project_folders_only,
            reorder_enabled,
            strings,
            depth,
            cx,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn render_sidebar_project_children_inner(
        &mut self,
        rt: &Rc<SidebarRuntimeRenderContext>,
        groups: &Rc<Vec<SidebarProjectProjection>>,
        project_index: usize,
        project_id: &str,
        session_ids: &[String],
        session_indices: &HashMap<&str, usize>,
        group_ids: Option<&[String]>,
        rename_target: Option<&str>,
        selected_session: Option<&str>,
        parent_folder_id: Option<String>,
        include_root_sessions: bool,
        legacy_project_folders_only: bool,
        reorder_enabled: bool,
        strings: &'static Strings,
        depth: usize,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if depth > 32 {
            return Vec::new();
        }
        let group = &groups[project_index];
        let mut items = if legacy_project_folders_only {
            sidebar_project_items_for_workspace_with_sort(
                &rt.org_view.organization,
                project_id,
                None,
                true,
                false,
                session_ids,
                group_ids.unwrap_or(&[]),
                &rt.org_view.pinned_session_ids,
                parent_folder_id.as_deref(),
                self.ui_state.sidebar.session_sort,
            )
        } else {
            sidebar_project_items_with_sort(
                &rt.org_view.organization,
                project_id,
                session_ids,
                &rt.org_view.pinned_session_ids,
                parent_folder_id.as_deref(),
                self.ui_state.sidebar.session_sort,
            )
        };
        if let Some(drag) = self.sidebar_session_drag_state.as_ref().filter(|drag| {
            drag.runtime_id == rt.runtime_id
                && drag.project_id == project_id
                && drag.flat_preview_enabled
                && cx.has_active_drag()
        }) {
            let preview_items = drag
                .preview_ids
                .iter()
                .cloned()
                .map(SidebarOrganizationItem::Session)
                .collect::<Vec<_>>();
            items = sidebar_organization_items_with_drag_preview(&items, &preview_items);
        }
        let entity = cx.weak_entity();
        let mut run = Vec::new();
        let mut workflow_run = Vec::new();
        let mut workflow_contains_selected = false;
        let fold_workflow_sessions = parent_folder_id.is_none() && include_root_sessions;
        let mut elements = Vec::with_capacity(items.len());
        for item in items {
            match item {
                SidebarOrganizationItem::Folder(folder_id) => {
                    push_sidebar_session_run(
                        rt,
                        &mut elements,
                        &mut run,
                        &entity,
                        groups,
                        project_index,
                        None,
                        project_id,
                        reorder_enabled,
                        true,
                        rename_target,
                        selected_session,
                        strings,
                    );
                    let collapsed = rt
                        .org_view
                        .organization
                        .collapsed_folder_ids
                        .contains(&folder_id);
                    let children = if collapsed {
                        Vec::new()
                    } else {
                        self.render_sidebar_project_children_inner(
                            rt,
                            groups,
                            project_index,
                            project_id,
                            session_ids,
                            session_indices,
                            group_ids,
                            rename_target,
                            selected_session,
                            Some(folder_id.clone()),
                            true,
                            legacy_project_folders_only,
                            reorder_enabled,
                            strings,
                            depth + 1,
                            cx,
                        )
                    };
                    elements.push(self.render_sidebar_folder(
                        rt,
                        folder_id,
                        Some(project_id.to_string()),
                        children,
                        reorder_enabled,
                        cx,
                    ));
                }
                SidebarOrganizationItem::Group(group_id)
                    if parent_folder_id.is_some() || include_root_sessions =>
                {
                    // Flush the flat session run so the group row keeps its
                    // place among the sessions it was dropped between.
                    push_sidebar_session_run(
                        rt,
                        &mut elements,
                        &mut run,
                        &entity,
                        groups,
                        project_index,
                        None,
                        project_id,
                        reorder_enabled,
                        true,
                        rename_target,
                        selected_session,
                        strings,
                    );
                    let collapsed = rt.org_view.organization.group_is_collapsed(&group_id);
                    let children = if collapsed {
                        Vec::new()
                    } else {
                        self.render_group_navigation(
                            rt,
                            &group_id,
                            &group.compact_sessions,
                            reorder_enabled,
                            cx,
                        )
                    };
                    elements.push(self.render_sidebar_group(
                        rt,
                        group_id,
                        &group.compact_sessions,
                        children,
                        reorder_enabled,
                        cx,
                    ));
                }
                SidebarOrganizationItem::Session(session_id)
                    if parent_folder_id.is_some() || include_root_sessions =>
                {
                    let is_wf_session = fold_workflow_sessions
                        && session_indices
                            .get(session_id.as_str())
                            .and_then(|&idx| group.compact_sessions.get(idx))
                            .is_some_and(|s| is_workflow_automation_session_title(&s.title));
                    if is_wf_session {
                        if selected_session == Some(session_id.as_str()) {
                            workflow_contains_selected = true;
                        }
                        if let Some(index) = session_indices.get(session_id.as_str()) {
                            workflow_run.push(*index);
                        }
                        continue;
                    }
                    if rt.is_focal {
                        self.sidebar_visible_session_ids.push(session_id.clone());
                    }
                    if let Some(index) = session_indices.get(session_id.as_str()) {
                        run.push(*index);
                    }
                    if rt.is_focal {
                        let children = self.render_delegated_subtree(&session_id, 0, cx);
                        if !children.is_empty() {
                            push_sidebar_session_run(
                                rt,
                                &mut elements,
                                &mut run,
                                &entity,
                                groups,
                                project_index,
                                None,
                                project_id,
                                reorder_enabled,
                                true,
                                rename_target,
                                selected_session,
                                strings,
                            );
                            elements.extend(children);
                        }
                    }
                }
                SidebarOrganizationItem::Project(_)
                | SidebarOrganizationItem::Session(_)
                | SidebarOrganizationItem::Group(_) => {}
            }
        }
        push_sidebar_session_run(
            rt,
            &mut elements,
            &mut run,
            &entity,
            groups,
            project_index,
            None,
            project_id,
            reorder_enabled,
            true,
            rename_target,
            selected_session,
            strings,
        );
        if !workflow_run.is_empty() {
            let drawer_key = format!("wf-drawer:{}:{project_id}", rt.runtime_id);
            let expanded = is_workflow_drawer_expanded(&drawer_key) || workflow_contains_selected;
            let count = workflow_run.len();
            elements.push(render_workflow_sessions_drawer_row(
                drawer_key, count, expanded, cx,
            ));
            if expanded {
                if rt.is_focal {
                    for &idx in &workflow_run {
                        if let Some(s) = group.compact_sessions.get(idx) {
                            self.sidebar_visible_session_ids
                                .push(s.id.as_str().to_string());
                        }
                    }
                }
                push_sidebar_session_run(
                    rt,
                    &mut elements,
                    &mut workflow_run,
                    &entity,
                    groups,
                    project_index,
                    None,
                    project_id,
                    false,
                    true,
                    rename_target,
                    selected_session,
                    strings,
                );
            }
        }
        elements
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn render_sidebar_workspace_children(
        &mut self,
        rt: &Rc<SidebarRuntimeRenderContext>,
        groups: &Rc<Vec<SidebarProjectProjection>>,
        project_index: usize,
        workspace_index: usize,
        parent_folder_id: Option<String>,
        reorder_enabled: bool,
        strings: &'static Strings,
        depth: usize,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if depth > 32 {
            return Vec::new();
        }
        let projection = &groups[project_index].workspaces[workspace_index];
        let project_id = projection.workspace.project_id.as_str().to_string();
        let workspace_id = projection.workspace.id.as_str().to_string();
        let session_ids = projection
            .sessions
            .iter()
            .map(|session| session.id.as_str().to_string())
            .collect::<Vec<_>>();
        let items = sidebar_project_items_for_workspace_with_sort(
            &rt.org_view.organization,
            &project_id,
            Some(&workspace_id),
            false,
            false,
            &session_ids,
            &rt.group_ids_for_workspace(&project_id, &workspace_id),
            &rt.org_view.pinned_session_ids,
            parent_folder_id.as_deref(),
            self.ui_state.sidebar.session_sort,
        );
        let session_indices = projection
            .sessions
            .iter()
            .enumerate()
            .map(|(index, session)| (session.id.as_str(), index))
            .collect::<HashMap<_, _>>();
        let entity = cx.weak_entity();
        // Owned, not borrowed: the row builders below take `&mut self`, so a
        // borrow of the workbench could not stay live across them.
        let rename_target = self
            .sidebar_renaming_session_id_for_runtime(&rt.runtime_id)
            .map(str::to_string);
        let selected_session = rt
            .is_focal
            .then(|| {
                self.selected_session_id
                    .as_ref()
                    .map(|id| id.as_str().to_string())
            })
            .flatten();
        let mut run = Vec::new();
        let mut workflow_run = Vec::new();
        let mut workflow_contains_selected = false;
        let fold_workflow_sessions = parent_folder_id.is_none();
        let mut elements = Vec::with_capacity(items.len());
        for item in items {
            match item {
                SidebarOrganizationItem::Folder(folder_id) => {
                    push_sidebar_session_run(
                        rt,
                        &mut elements,
                        &mut run,
                        &entity,
                        groups,
                        project_index,
                        Some(workspace_index),
                        &project_id,
                        reorder_enabled,
                        false,
                        rename_target.as_deref(),
                        selected_session.as_deref(),
                        strings,
                    );
                    let collapsed = rt
                        .org_view
                        .organization
                        .collapsed_folder_ids
                        .contains(&folder_id);
                    let children = if collapsed {
                        Vec::new()
                    } else {
                        self.render_sidebar_workspace_children(
                            rt,
                            groups,
                            project_index,
                            workspace_index,
                            Some(folder_id.clone()),
                            reorder_enabled,
                            strings,
                            depth + 1,
                            cx,
                        )
                    };
                    elements.push(self.render_sidebar_folder(
                        rt,
                        folder_id,
                        Some(project_id.clone()),
                        children,
                        reorder_enabled,
                        cx,
                    ));
                }
                SidebarOrganizationItem::Group(group_id) => {
                    // Flush the flat session run so the group row keeps its
                    // place among the sessions it was dropped between.
                    push_sidebar_session_run(
                        rt,
                        &mut elements,
                        &mut run,
                        &entity,
                        groups,
                        project_index,
                        Some(workspace_index),
                        &project_id,
                        reorder_enabled,
                        false,
                        rename_target.as_deref(),
                        selected_session.as_deref(),
                        strings,
                    );
                    let collapsed = rt.org_view.organization.group_is_collapsed(&group_id);
                    let children = if collapsed {
                        Vec::new()
                    } else {
                        self.render_group_navigation(
                            rt,
                            &group_id,
                            &projection.sessions,
                            reorder_enabled,
                            cx,
                        )
                    };
                    elements.push(self.render_sidebar_group(
                        rt,
                        group_id,
                        &projection.sessions,
                        children,
                        reorder_enabled,
                        cx,
                    ));
                }
                SidebarOrganizationItem::Session(session_id) => {
                    let is_wf_session = fold_workflow_sessions
                        && session_indices
                            .get(session_id.as_str())
                            .and_then(|&idx| projection.sessions.get(idx))
                            .is_some_and(|s| is_workflow_automation_session_title(&s.title));
                    if is_wf_session {
                        if selected_session.as_deref() == Some(session_id.as_str()) {
                            workflow_contains_selected = true;
                        }
                        if let Some(index) = session_indices.get(session_id.as_str()) {
                            workflow_run.push(*index);
                        }
                        continue;
                    }
                    if rt.is_focal {
                        self.sidebar_visible_session_ids.push(session_id.clone());
                    }
                    if let Some(index) = session_indices.get(session_id.as_str()) {
                        run.push(*index);
                    }
                    // The delegated subtree hangs off the row that created it.
                    // The run is flushed first so the child block lands in
                    // reading order instead of after the next unrelated band.
                    if rt.is_focal {
                        let children = self.render_delegated_subtree(&session_id, 0, cx);
                        if !children.is_empty() {
                            push_sidebar_session_run(
                                rt,
                                &mut elements,
                                &mut run,
                                &entity,
                                groups,
                                project_index,
                                Some(workspace_index),
                                &project_id,
                                reorder_enabled,
                                false,
                                rename_target.as_deref(),
                                selected_session.as_deref(),
                                strings,
                            );
                            elements.extend(children);
                        }
                    }
                }
                SidebarOrganizationItem::Project(_) => {}
            }
        }
        push_sidebar_session_run(
            rt,
            &mut elements,
            &mut run,
            &entity,
            groups,
            project_index,
            Some(workspace_index),
            &project_id,
            reorder_enabled,
            false,
            rename_target.as_deref(),
            selected_session.as_deref(),
            strings,
        );
        if !workflow_run.is_empty() {
            let drawer_key = format!("wf-drawer:{}:{project_id}:{workspace_id}", rt.runtime_id);
            let expanded = is_workflow_drawer_expanded(&drawer_key) || workflow_contains_selected;
            let count = workflow_run.len();
            elements.push(render_workflow_sessions_drawer_row(
                drawer_key, count, expanded, cx,
            ));
            if expanded {
                if rt.is_focal {
                    for &idx in &workflow_run {
                        if let Some(s) = projection.sessions.get(idx) {
                            self.sidebar_visible_session_ids
                                .push(s.id.as_str().to_string());
                        }
                    }
                }
                push_sidebar_session_run(
                    rt,
                    &mut elements,
                    &mut workflow_run,
                    &entity,
                    groups,
                    project_index,
                    Some(workspace_index),
                    &project_id,
                    false,
                    false,
                    rename_target.as_deref(),
                    selected_session.as_deref(),
                    strings,
                );
            }
        }
        elements
    }

    /// The distinct Agent identities a group shows, in member order.
    ///
    /// The stacked avatars answer "which Agents work in this group", so a
    /// second session of the same Agent does not add a second avatar.
    pub(in crate::app) fn session_group_agent_identities(
        &self,
        group: &SessionGroupUiState,
    ) -> Vec<String> {
        let mut identities = Vec::new();
        for member_id in &group.member_session_ids {
            let Some(session) = self.registered_session(member_id) else {
                continue;
            };
            let identity = session.agent_id.as_str().to_string();
            if !identities.contains(&identity) {
                identities.push(identity);
            }
        }
        identities
    }

    /// The stacked Agent avatars of one group row.
    ///
    /// The stack is built explicitly rather than through `AvatarGroup` so the
    /// leftmost avatar lands exactly on the row's content origin: the kit group
    /// lays its children out in a reversed flex with negative margins, which
    /// makes the stack's left edge depend on its own content width.
    /// each `Avatar` takes the Agent's brand SVG so a group reads as its Agents
    /// rather than as a set of initials.
    /// The pane of `host` that currently shows `session_id`, if any.
    pub(in crate::app) fn session_group_session_pane(
        &self,
        host: &PaneHostKey,
        session_id: &str,
    ) -> Option<String> {
        self.pane_layout(host)?
            .tree
            .pane_containing_session(session_id)
    }

    /// The most actionable status among a group's members.
    ///
    /// A collapsed group hides its member rows, so the group row carries what
    /// they would have shown. An expanded group does not: every member row
    /// already reports its own state, and repeating the aggregate above them
    /// would say the same thing twice.
    ///
    /// `None` means the members are all idle and read, which is when the row
    /// shows the member count instead.
    pub(in crate::app) fn session_group_status(
        &self,
        group: &SessionGroupUiState,
    ) -> Option<SidebarWorkspaceStatus> {
        let mut summary = vibex_desktop_model::WorkspaceAgentSummary::default();
        let mut awaiting_user = false;
        let mut has_unread_completion = false;
        let mut turn_pending = false;
        for member_id in &group.member_session_ids {
            let Some(session) = self.registered_session(member_id) else {
                continue;
            };
            // The aggregate counts what the member rows report, which for a
            // terminal session is its Agent's observed activity rather than the
            // fact that its session row is open.
            let state = session.display_state();
            summary.total += 1;
            match state {
                AgentSessionState::Running | AgentSessionState::Initializing => {
                    summary.running += 1;
                }
                AgentSessionState::NeedsInput => summary.needs_input += 1,
                AgentSessionState::Error => summary.failed += 1,
                _ => {}
            }
            awaiting_user |= session_awaits_user_input(
                state,
                &self.pending_user_request_ids,
                member_id.as_str(),
            );
            has_unread_completion |= !session_display_state_suppresses_unread(state)
                && self
                    .unread_agent_completion_session_ids
                    .contains(member_id.as_str());
            turn_pending |= self.session_turn_pending(&session.id);
        }
        let status = sidebar_workspace_status(
            summary,
            false,
            false,
            has_unread_completion,
            awaiting_user,
            turn_pending,
        );
        (status != SidebarWorkspaceStatus::Complete).then_some(status)
    }

    pub(in crate::app) fn session_group_avatars(
        &self,
        group: &SessionGroupUiState,
        cx: &App,
    ) -> AnyElement {
        let identities = self.session_group_agent_identities(group);
        Self::render_agent_avatar_stack(&identities, cx)
    }

    pub(in crate::app) fn session_group_status_for_runtime(
        &self,
        rt: &SidebarRuntimeRenderContext,
        group: &SessionGroupUiState,
        sessions: &[AgentSession],
    ) -> Option<SidebarWorkspaceStatus> {
        let mut summary = vibex_desktop_model::WorkspaceAgentSummary::default();
        let mut awaiting_user = false;
        let mut has_unread_completion = false;
        for member_id in &group.member_session_ids {
            let Some(session) = sessions
                .iter()
                .find(|session| session.id.as_str() == member_id.as_str())
            else {
                continue;
            };
            let state = session.display_state();
            summary.total += 1;
            match state {
                AgentSessionState::Running | AgentSessionState::Initializing => {
                    summary.running += 1;
                }
                AgentSessionState::NeedsInput => {
                    summary.needs_input += 1;
                    awaiting_user = true;
                }
                AgentSessionState::Error => summary.failed += 1,
                _ => {}
            }
            has_unread_completion |= !session_display_state_suppresses_unread(state)
                && rt.org_view.unread_session_ids.contains(member_id.as_str());
        }
        let status = sidebar_workspace_status(
            summary,
            false,
            false,
            has_unread_completion,
            awaiting_user,
            false,
        );
        (status != SidebarWorkspaceStatus::Complete).then_some(status)
    }

    pub(in crate::app) fn session_group_avatars_for_runtime(
        &self,
        group: &SessionGroupUiState,
        sessions: &[AgentSession],
        cx: &App,
    ) -> AnyElement {
        let mut identities = Vec::new();
        for member_id in &group.member_session_ids {
            let Some(session) = sessions
                .iter()
                .find(|session| session.id.as_str() == member_id.as_str())
            else {
                continue;
            };
            let identity = session.agent_id.as_str().to_string();
            if !identities.contains(&identity) {
                identities.push(identity);
            }
        }
        Self::render_agent_avatar_stack(&identities, cx)
    }

    pub(in crate::app) fn render_agent_avatar_stack(identities: &[String], cx: &App) -> AnyElement {
        // A polychrome brand mark keeps its embedded colours and is drawn as an
        // image. A monochrome mark is an alpha mask, so it has to be painted
        // with the sidebar foreground or it would stay black and disappear on
        // the dark surface.
        let themed_color = cx.theme().sidebar_foreground.opacity(0.80);
        // Overlapping avatars are pulled together with negative margins, which
        // makes the row's measured width smaller than what it paints. Reserving
        // the painted width keeps the group name from sliding under the stack.
        let shown = identities
            .iter()
            .filter(|identity| agent_brand_asset(identity).is_some())
            .count()
            .min(SESSION_GROUP_AVATAR_LIMIT);
        let chip = usize::from(identities.len() > SESSION_GROUP_AVATAR_LIMIT);
        let slots = shown + chip;
        let stack_width = if slots == 0 {
            0.0
        } else {
            SESSION_GROUP_AVATAR_SIZE
                + (slots - 1) as f32 * (SESSION_GROUP_AVATAR_SIZE - SESSION_GROUP_AVATAR_OVERLAP)
        };
        let mut stack = h_flex()
            .flex_none()
            .items_center()
            .when(slots > 0, |this| this.w(px(stack_width)));
        for (index, identity) in identities.iter().enumerate() {
            if index >= SESSION_GROUP_AVATAR_LIMIT {
                break;
            }
            let Some(asset) = agent_brand_asset(identity) else {
                continue;
            };
            // The avatar is sized from the same constant the stack reserves,
            // so the painted diameter and the reserved width cannot drift.
            let avatar = if asset.uses_current_color {
                Avatar::new()
                    .with_size(px(SESSION_GROUP_AVATAR_SIZE))
                    .placeholder(
                        Icon::default()
                            .path(asset.path)
                            .size(px(SESSION_GROUP_AVATAR_LOGO_SIZE))
                            .text_color(themed_color),
                    )
            } else {
                Avatar::new()
                    .with_size(px(SESSION_GROUP_AVATAR_SIZE))
                    .src(asset.path)
            };
            stack = stack.child(
                div()
                    .flex_none()
                    .when(index > 0, |this| this.ml(px(-SESSION_GROUP_AVATAR_OVERLAP)))
                    .child(avatar),
            );
        }
        if identities.len() > SESSION_GROUP_AVATAR_LIMIT {
            stack = stack.child(
                div()
                    .flex_none()
                    .ml(px(-SESSION_GROUP_AVATAR_OVERLAP))
                    .child(
                        div()
                            .flex_none()
                            .size(px(SESSION_GROUP_AVATAR_SIZE))
                            .rounded_full()
                            .bg(cx.theme().secondary)
                            .border_1()
                            .border_color(cx.theme().border)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!(
                                "+{}",
                                identities.len() - SESSION_GROUP_AVATAR_LIMIT
                            )),
                    ),
            );
        }
        stack.into_any_element()
    }

    // -- Session group workspace ------------------------------------------

    /// The split workspace that owns the center column right now.
    ///
    /// The ad-hoc split wins while it holds the selected session: it is only
    /// ever opened explicitly, so a session that is also a group member shows
    /// the split the reader asked for. Selecting a session the split does not
    /// hold leaves split view without discarding it, the way a group behaves.
    ///
    /// A group of one is deliberately not a workspace: it renders exactly like
    /// the session it holds, so creating a group never changes the view until a
    /// second session joins it.
    ///
    /// This runs several times per frame, so it answers with the host's key
    /// and leaves the layout where it is; [`Self::pane_layout`] borrows it.
    pub(in crate::app) fn active_pane_host(&self) -> Option<PaneHostKey> {
        let session_id = self.selected_session_id.as_ref()?;
        if self.ad_hoc_pane_layout.as_ref().is_some_and(|layout| {
            layout
                .tree
                .pane_containing_session(session_id.as_str())
                .is_some()
        }) {
            return Some(PaneHostKey::AdHoc);
        }
        let organization = &self.ui_state.sidebar.organization;
        let group_id = organization.group_of_session(session_id.as_str())?;
        let group = organization.group(group_id)?;
        (group.member_count() > 1).then(|| PaneHostKey::Group(group_id.to_string()))
    }

    /// The session group that hosts the active split, when the host is one.
    ///
    /// Group-only chrome — the title bar's group heading, the Agent-requested
    /// presentation — reads the group through this; everything about the
    /// panes themselves goes through [`Self::pane_layout`].
    pub(in crate::app) fn active_host_group(&self) -> Option<(&str, &SessionGroupUiState)> {
        let PaneHostKey::Group(group_id) = self.active_pane_host()? else {
            return None;
        };
        self.ui_state
            .sidebar
            .organization
            .groups
            .get_key_value(group_id.as_str())
            .map(|(group_id, group)| (group_id.as_str(), group))
    }

    pub(in crate::app) fn pane_layout(&self, host: &PaneHostKey) -> Option<&PaneLayout> {
        match host {
            PaneHostKey::Group(group_id) => self
                .ui_state
                .sidebar
                .organization
                .group(group_id)
                .map(|group| &group.pane_layout),
            PaneHostKey::AdHoc => self.ad_hoc_pane_layout.as_ref(),
        }
    }

    pub(in crate::app) fn pane_layout_mut(
        &mut self,
        host: &PaneHostKey,
    ) -> Option<&mut PaneLayout> {
        match host {
            PaneHostKey::Group(group_id) => self
                .ui_state
                .sidebar
                .organization
                .group_mut(group_id)
                .map(|group| &mut group.pane_layout),
            PaneHostKey::AdHoc => self.ad_hoc_pane_layout.as_mut(),
        }
    }

    /// Every session a host holds, shown or tabbed: a group's members, or the
    /// sessions an ad-hoc layout places in its panes.
    pub(in crate::app) fn pane_host_session_ids(&self, host: &PaneHostKey) -> Vec<String> {
        match host {
            PaneHostKey::Group(group_id) => self
                .ui_state
                .sidebar
                .organization
                .group(group_id)
                .map(|group| group.member_session_ids.clone())
                .unwrap_or_default(),
            PaneHostKey::AdHoc => self
                .ad_hoc_pane_layout
                .as_ref()
                .map(|layout| layout.tree.ordered_session_ids())
                .unwrap_or_default(),
        }
    }

    /// Records a change the user made to a host's pane layout.
    ///
    /// A group's layout is part of the user's group: the change is synced to
    /// the runtime, queues a window-state save, and the sidebar's observers
    /// are told. An ad-hoc layout is local to this desktop: it is settled,
    /// which dissolves a split that has nothing left to split, and saved
    /// under the runtime authority on screen in `DesktopUiStateV1::session_split`
    /// — never synced, never published, and never part of the sidebar
    /// organization, so it cannot move the sidebar revision.
    pub(in crate::app) fn commit_pane_layout_change(&mut self, host: &PaneHostKey) {
        match host {
            PaneHostKey::Group(group_id) => {
                self.sync_user_session_group(group_id);
                self.queue_ui_state();
                self.publish_sidebar_invalidation();
            }
            PaneHostKey::AdHoc => {
                self.settle_ad_hoc_pane_layout();
                self.store_ad_hoc_pane_layout();
            }
        }
    }

    /// Writes the ad-hoc split on screen into `DesktopUiStateV1::session_split`
    /// under the active runtime authority, or removes that authority's entry
    /// once the split is gone. A save is queued only when the stored layout
    /// actually changed.
    pub(in crate::app) fn store_ad_hoc_pane_layout(&mut self) {
        let authority = self.ui_state.sidebar.active_authority().to_string();
        let next = self
            .ad_hoc_pane_layout
            .as_ref()
            .filter(|layout| !layout.has_nothing_to_split())
            .cloned();
        if self.ui_state.session_split.get(&authority) == next.as_ref() {
            return;
        }
        match next {
            Some(layout) => {
                self.ui_state.session_split.insert(authority, layout);
            }
            None => {
                self.ui_state.session_split.remove(&authority);
            }
        }
        self.queue_ui_state();
    }

    /// Brings back the ad-hoc split saved for the active runtime authority.
    ///
    /// It runs once that authority's session list has loaded, so a session
    /// that no longer exists — deleted, archived, or never seen again — can be
    /// told apart from one that is still on its way. Panes left with none of
    /// their sessions are dropped, the layout is held to
    /// `SESSION_GROUP_PANE_LIMIT`, and a split with nothing left to split is
    /// forgotten instead of restored. Nothing loads until the split is on
    /// screen: its panes fetch their timelines when they are painted, exactly
    /// as a group's do.
    pub(in crate::app) fn restore_ad_hoc_pane_layout(&mut self) {
        if !self.sessions_loaded || self.ad_hoc_pane_layout.is_some() {
            return;
        }
        let authority = self.ui_state.sidebar.active_authority().to_string();
        let Some(mut layout) = self.ui_state.session_split.get(&authority).cloned() else {
            return;
        };
        let known: BTreeSet<String> = layout
            .tree
            .ordered_session_ids()
            .into_iter()
            .filter(|id| self.session_can_join_ad_hoc_split(id))
            .collect();
        layout.normalize_persisted();
        layout.normalize_free(&known);
        if !layout.has_nothing_to_split() {
            self.ad_hoc_pane_layout = Some(layout);
        }
        self.store_ad_hoc_pane_layout();
        if let Some(selected) = self.selected_session_id.clone() {
            self.sync_session_group_focus(&selected);
        }
    }

    /// Dissolves the ad-hoc split once it has nothing left to split.
    ///
    /// A split of one pane holding one session is the plain session view with
    /// extra chrome, so it goes back to being exactly that. A split whose every
    /// session is gone dissolves whatever empty panes it kept: it holds no
    /// session that could select it, so it could never be shown again.
    pub(in crate::app) fn settle_ad_hoc_pane_layout(&mut self) {
        let spent = self
            .ad_hoc_pane_layout
            .as_ref()
            .is_some_and(PaneLayout::has_nothing_to_split);
        if spent {
            self.dissolve_ad_hoc_pane_layout();
        }
    }

    /// Takes sessions that are gone — deleted, archived, or being removed —
    /// out of the ad-hoc split, and dissolves the split if that spent it.
    ///
    /// The split has no member list to reconcile against, so it keeps exactly
    /// the sessions this window still knows.
    pub(in crate::app) fn prune_ad_hoc_pane_layout(&mut self) {
        let Some(layout) = self.ad_hoc_pane_layout.as_ref() else {
            return;
        };
        let held = layout.tree.ordered_session_ids();
        let known: BTreeSet<String> = held
            .iter()
            .filter(|id| self.session_can_join_ad_hoc_split(id))
            .cloned()
            .collect();
        if known.len() == held.len() {
            return;
        }
        let gone: Vec<String> = held.into_iter().filter(|id| !known.contains(id)).collect();
        if let Some(layout) = self.ad_hoc_pane_layout.as_mut() {
            layout.normalize_free(&known);
        }
        self.settle_ad_hoc_pane_layout();
        self.store_ad_hoc_pane_layout();
        self.release_group_session_views(&gone);
    }

    /// Drops the ad-hoc split and the pane views it owned, and forgets the
    /// saved copy. The sessions it held stay where they are; only their split
    /// goes.
    pub(in crate::app) fn dissolve_ad_hoc_pane_layout(&mut self) {
        self.park_ad_hoc_pane_layout();
        self.store_ad_hoc_pane_layout();
    }

    /// Takes the ad-hoc split off this window and releases its pane views,
    /// leaving the copy saved under its runtime authority alone. Switching
    /// authority parks the split this way, and coming back restores it.
    pub(in crate::app) fn park_ad_hoc_pane_layout(&mut self) {
        let Some(layout) = self.ad_hoc_pane_layout.take() else {
            return;
        };
        self.session_group_pane_views
            .retain(|(view_host, _), _| *view_host != PaneHostKey::AdHoc);
        self.release_group_session_views(&layout.tree.ordered_session_ids());
    }

    /// Whether `session_id` is a session the ad-hoc split may hold: one this
    /// window knows that no deletion, archive or removal has taken off the
    /// sidebar. Every way into the split asks this, and pruning keeps exactly
    /// the sessions that still answer yes.
    pub(in crate::app) fn session_can_join_ad_hoc_split(&self, session_id: &str) -> bool {
        self.registered_session(session_id).is_some()
            && !self.session_hidden_from_sidebar(session_id)
            && !self.is_side_chat_session_id(session_id)
    }

    /// Whether the ad-hoc split is what the reader is looking at: it holds the
    /// selected session, and the conversation view is in front — not Bot mode,
    /// Settings, Usage, Management or the new-session flow.
    ///
    /// The split outlives those pages, so `active_pane_host` alone answers for
    /// a split hidden behind them; a gesture on the split asks this instead.
    pub(in crate::app) fn ad_hoc_split_on_screen(&self) -> bool {
        self.conversation_context_active()
            && !self.bot_shell.bot_mode
            && !self.settings_open
            && self.active_pane_host() == Some(PaneHostKey::AdHoc)
    }

    /// Whether "Open in split" (Alt-click, the row menu) can put `session_id`
    /// in a new pane beside the selected session, and why not when it cannot.
    ///
    /// This mirrors what `open_session_in_ad_hoc_split` refuses for a split
    /// region, so a disabled menu item and a refused gesture never disagree.
    pub(in crate::app) fn open_in_split_availability(
        &self,
        session_id: &str,
    ) -> OpenInSplitAvailability {
        if self.new_session_open {
            return OpenInSplitAvailability::NothingToSplitBeside;
        }
        let Some(selected) = self.selected_session_id.as_ref() else {
            return OpenInSplitAvailability::NothingToSplitBeside;
        };
        if selected.as_str() == session_id
            || !self.session_can_join_ad_hoc_split(selected.as_str())
            || !self.session_can_join_ad_hoc_split(session_id)
        {
            return OpenInSplitAvailability::NothingToSplitBeside;
        }
        // A fresh split starts from one pane; only a split already in front
        // grows, so only its pane count can be at the limit.
        let full = self.active_pane_host() == Some(PaneHostKey::AdHoc)
            && self.ad_hoc_pane_layout.as_ref().is_some_and(|layout| {
                layout.tree.pane_count() >= vibex_desktop_model::SESSION_GROUP_PANE_LIMIT
            });
        if full {
            OpenInSplitAvailability::PaneLimitReached
        } else {
            OpenInSplitAvailability::Available
        }
    }

    /// Opens `session_id` beside the session the reader is looking at.
    ///
    /// `region` is where it lands relative to the selected session's pane:
    /// `Right` and `Bottom` split it, the tab strip and the content make it a
    /// tab of that pane. Without an open ad-hoc split the split is seeded from
    /// the plain session view — the selected session in one pane — so this is
    /// the single entry point Alt-click, "Open in split" and an edge drop on the
    /// session view share. An ad-hoc split already in front grows instead.
    ///
    /// Nothing is grouped and nothing is synced: the split is local to this
    /// window. It is bounded by `SESSION_GROUP_PANE_LIMIT`; a split that would
    /// pass it is refused without changing anything. The opened session takes
    /// the selection, so the pane the reader asked for holds the keyboard.
    pub(in crate::app) fn open_session_in_ad_hoc_split(
        &mut self,
        session_id: &str,
        region: SessionGroupPaneDropRegion,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.new_session_open {
            return false;
        }
        let Some(selected) = self.selected_session_id.clone() else {
            return false;
        };
        if selected.as_str() == session_id
            || !self.session_can_join_ad_hoc_split(selected.as_str())
            || !self.session_can_join_ad_hoc_split(session_id)
        {
            return false;
        }
        let Ok(opened_id) = VibexSessionId::parse(session_id) else {
            return false;
        };
        let current = (self.active_pane_host() == Some(PaneHostKey::AdHoc))
            .then(|| self.ad_hoc_pane_layout.clone())
            .flatten();
        let growing = current.is_some();
        let (mut layout, pane_id) = match current {
            Some(layout) => {
                let Some(pane_id) = layout.tree.pane_containing_session(selected.as_str()) else {
                    return false;
                };
                (layout, pane_id)
            }
            None => (
                PaneLayout::single_pane(
                    vibex_desktop_model::SESSION_GROUP_MAIN_PANE_ID,
                    &[selected.as_str().to_string()],
                ),
                vibex_desktop_model::SESSION_GROUP_MAIN_PANE_ID.to_string(),
            ),
        };
        let changed = match region {
            SessionGroupPaneDropRegion::Right | SessionGroupPaneDropRegion::Bottom => {
                let direction = if region == SessionGroupPaneDropRegion::Right {
                    vibex_desktop_model::SplitDirection::Horizontal
                } else {
                    vibex_desktop_model::SplitDirection::Vertical
                };
                layout
                    .split_with_new_session(
                        &pane_id,
                        session_id,
                        direction,
                        RequestId::new().to_string(),
                        RequestId::new().to_string(),
                    )
                    .is_some()
            }
            SessionGroupPaneDropRegion::TabGroup | SessionGroupPaneDropRegion::Content => {
                layout.add_session_to_pane(&pane_id, session_id)
            }
        };
        self.session_group_pane_drop_target = None;
        if !changed {
            cx.notify();
            return false;
        }
        if !growing {
            // A fresh split replaces one the reader had left: its panes were
            // keyed by the same ids, and their views must not paint the old
            // layout's sessions for a frame.
            self.dissolve_ad_hoc_pane_layout();
        }
        self.ad_hoc_pane_layout = Some(layout);
        self.commit_pane_layout_change(&PaneHostKey::AdHoc);
        self.select_session(opened_id, cx);
        cx.notify();
        true
    }

    /// Alt-click and "Open in split": opens `session_id` in a new pane beside
    /// the selected session, to the right or below.
    pub(in crate::app) fn open_in_split(
        &mut self,
        session_id: &str,
        direction: vibex_desktop_model::SplitDirection,
        cx: &mut Context<Self>,
    ) -> bool {
        let region = match direction {
            vibex_desktop_model::SplitDirection::Horizontal => SessionGroupPaneDropRegion::Right,
            vibex_desktop_model::SplitDirection::Vertical => SessionGroupPaneDropRegion::Bottom,
        };
        self.open_session_in_ad_hoc_split(session_id, region, cx)
    }

    /// Closes the focused pane of the ad-hoc split on screen (Ctrl+Alt+W).
    ///
    /// Only a split the reader is looking at answers: one left behind Bot
    /// mode, Settings or another page is not touched, and the chord is not
    /// taken. The sessions the pane held leave the split and stay ordinary
    /// sessions. What is left settles like any other change to the split — it
    /// stays a split while it has two panes or two tabs, and dissolves to the
    /// plain view once it has nothing left to split. Closing the split's only
    /// pane is leaving the split, so that dissolves it whatever tabs it holds.
    /// A group's panes are left alone: closing one would have to decide what
    /// its members become.
    pub(in crate::app) fn close_focused_ad_hoc_pane(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.ad_hoc_split_on_screen() {
            return false;
        }
        let Some(layout) = self.ad_hoc_pane_layout.as_mut() else {
            return false;
        };
        if layout.tree.pane_count() <= 1 {
            self.dissolve_ad_hoc_pane_layout();
            self.sync_selected_session_workspace_scope(cx);
            cx.notify();
            return true;
        }
        let pane_id = self
            .selected_session_id
            .as_ref()
            .and_then(|selected| layout.tree.pane_containing_session(selected.as_str()))
            .unwrap_or_else(|| layout.focused_pane_id.clone());
        let Some(removed) = layout.close_pane(&pane_id) else {
            return false;
        };
        // The keyboard moves to the pane focus was repaired to, or to any
        // session the split still shows when that pane is an empty one.
        let next_session = layout
            .focused_session_id()
            .or_else(|| layout.painted_session_ids().into_iter().next());
        self.commit_pane_layout_change(&PaneHostKey::AdHoc);
        self.release_group_session_views(&removed);
        if let Some(next) = next_session.and_then(|id| VibexSessionId::parse(id).ok())
            && self.selected_session_id.as_ref() != Some(&next)
        {
            self.select_session(next, cx);
        } else {
            self.sync_selected_session_workspace_scope(cx);
        }
        cx.notify();
        true
    }

    pub(in crate::app) fn sync_selected_session_workspace_scope(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self
            .selected_session_id
            .as_ref()
            .and_then(|id| self.registered_session(id.as_str()))
            .cloned()
        else {
            return;
        };
        let state_owner = self.workspace_state_owner(&session);
        self.switch_workspace_layout_owner(Some(state_owner.clone()), cx);
        self.ui_state.workbench.selected_workspace_id =
            Some(session.workspace_id.as_str().to_string());
        if let Some(backend) = self.backend.clone() {
            self.code_workbench.update(cx, |workbench, cx| {
                workbench.sync_workspace(
                    backend,
                    session.workspace_id,
                    std::path::PathBuf::from(session.workspace_root),
                    Some(state_owner),
                    cx,
                )
            });
        }
    }

    /// Whether the ad-hoc split can be saved as a session group. See
    /// [`SaveSplitAsGroupAvailability`].
    pub(in crate::app) fn save_split_as_group_availability(&self) -> SaveSplitAsGroupAvailability {
        let session_ids = self
            .ad_hoc_pane_layout
            .as_ref()
            .map(|layout| layout.tree.ordered_session_ids())
            .unwrap_or_default();
        if session_ids.len() < 2 {
            return SaveSplitAsGroupAvailability::TooFewSessions;
        }
        let mut scope: Option<(String, String)> = None;
        for session_id in &session_ids {
            let Some(session) = self.registered_session(session_id) else {
                return SaveSplitAsGroupAvailability::MixedWorktrees;
            };
            let candidate = (
                session.project_id.as_str().to_string(),
                session.workspace_id.as_str().to_string(),
            );
            match scope.as_ref() {
                Some(existing) if *existing != candidate => {
                    return SaveSplitAsGroupAvailability::MixedWorktrees;
                }
                Some(_) => {}
                None => scope = Some(candidate),
            }
        }
        if session_ids.iter().any(|session_id| {
            self.ui_state
                .sidebar
                .organization
                .group_of_session(session_id)
                .is_some()
        }) {
            return SaveSplitAsGroupAvailability::AlreadyGrouped;
        }
        let Some((project_id, workspace_id)) = scope else {
            return SaveSplitAsGroupAvailability::TooFewSessions;
        };
        SaveSplitAsGroupAvailability::Available {
            project_id,
            workspace_id,
            session_ids,
        }
    }

    /// Turns the ad-hoc split on screen into a session group ("Save as
    /// group").
    ///
    /// The group is created through the same path a sidebar selection uses,
    /// so it is named, placed, synced and offered for renaming exactly like
    /// one; it then takes the split's arrangement as its own layout. The split
    /// itself is dissolved and its saved copy forgotten: the group is what
    /// shows these sessions from now on.
    pub(in crate::app) fn save_ad_hoc_split_as_group(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.ad_hoc_split_on_screen() {
            return false;
        }
        let SaveSplitAsGroupAvailability::Available {
            project_id,
            workspace_id,
            session_ids,
        } = self.save_split_as_group_availability()
        else {
            return false;
        };
        let Some(layout) = self.ad_hoc_pane_layout.clone() else {
            return false;
        };
        self.create_session_group(&project_id, &workspace_id, &session_ids, window, cx);
        let Some(group_id) = session_ids.first().and_then(|session_id| {
            self.ui_state
                .sidebar
                .organization
                .group_of_session(session_id)
                .map(str::to_string)
        }) else {
            return false;
        };
        if let Some(group) = self.ui_state.sidebar.organization.group_mut(&group_id) {
            group.pane_layout = layout;
            group.normalize();
        }
        self.dissolve_ad_hoc_pane_layout();
        if let Some(selected) = self.selected_session_id.clone() {
            self.sync_session_group_focus(&selected);
        }
        self.commit_pane_layout_change(&PaneHostKey::Group(group_id));
        self.sync_selected_session_workspace_scope(cx);
        cx.notify();
        true
    }

    /// Picks the most recent eligible session not already shown in `excluded`,
    /// preferring sessions from the active session's project.
    pub(in crate::app) fn pick_ad_hoc_split_candidate(
        &self,
        excluded: &[String],
    ) -> Option<String> {
        let selected = self.selected_session_id.as_ref()?.as_str();
        let selected_project = self
            .registered_session(selected)
            .map(|session| session.project_id.clone());
        self.sessions
            .iter()
            .filter(|session| {
                !excluded.iter().any(|id| id == session.id.as_str())
                    && self.open_in_split_availability(session.id.as_str())
                        == OpenInSplitAvailability::Available
            })
            .max_by_key(|session| {
                let same_project = selected_project
                    .as_ref()
                    .is_some_and(|project_id| *project_id == session.project_id);
                (
                    same_project,
                    session.last_message_at_ms.max(session.updated_at_ms),
                )
            })
            .map(|session| session.id.as_str().to_string())
    }

    /// Splits the focused conversation pane to the right or below via keyboard
    /// shortcut (`Cmd+\` / `Cmd+Shift+\`) or command palette.
    pub(in crate::app) fn split_active_session_pane(
        &mut self,
        direction: vibex_desktop_model::SplitDirection,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.new_session_open
            || self.bot_shell.bot_mode
            || self.settings_open
            || !self.conversation_context_active()
        {
            return false;
        }
        if let Some(host) = self.active_pane_host() {
            if host == PaneHostKey::AdHoc {
                let painted = self
                    .ad_hoc_pane_layout
                    .as_ref()
                    .map(|layout| layout.painted_session_ids())
                    .unwrap_or_default();
                if let Some(candidate) = self.pick_ad_hoc_split_candidate(&painted) {
                    return self.open_in_split(&candidate, direction, cx);
                }
            }
            let selected_session = self
                .selected_session_id
                .as_ref()
                .map(|id| id.as_str().to_string());
            let changed = self.pane_layout_mut(&host).is_some_and(|layout| {
                let pane_id = selected_session
                    .as_deref()
                    .and_then(|selected| layout.tree.pane_containing_session(selected))
                    .unwrap_or_else(|| layout.focused_pane_id.clone());
                let active_in_multi_tab = layout
                    .tree
                    .find_pane(&pane_id)
                    .filter(|pane| pane.session_ids.len() >= 2)
                    .and_then(|pane| pane.active_session_id.clone());
                let new_pane = if let Some(active_session_id) = active_in_multi_tab {
                    layout.tree.split_with_session(
                        &pane_id,
                        &active_session_id,
                        direction,
                        RequestId::new().to_string(),
                        RequestId::new().to_string(),
                        SessionGroupSplitPosition::After,
                    )
                } else {
                    layout.tree.split_open_pane(
                        &pane_id,
                        direction,
                        RequestId::new().to_string(),
                        RequestId::new().to_string(),
                        SessionGroupSplitPosition::After,
                    )
                };
                if let Some(new_pane_id) = new_pane {
                    layout.focus_pane(&new_pane_id);
                    true
                } else {
                    false
                }
            });
            if changed {
                self.commit_pane_layout_change(&host);
                cx.notify();
            }
            return changed;
        }

        let Some(selected) = self.selected_session_id.clone() else {
            return false;
        };
        if !self.session_can_join_ad_hoc_split(selected.as_str()) {
            return false;
        }
        if let Some(candidate) = self.pick_ad_hoc_split_candidate(&[selected.as_str().to_string()])
        {
            return self.open_in_split(&candidate, direction, cx);
        }
        let mut layout = PaneLayout::single_pane(
            vibex_desktop_model::SESSION_GROUP_MAIN_PANE_ID,
            &[selected.as_str().to_string()],
        );
        let Some(new_pane_id) = layout.tree.split_open_pane(
            vibex_desktop_model::SESSION_GROUP_MAIN_PANE_ID,
            direction,
            RequestId::new().to_string(),
            RequestId::new().to_string(),
            SessionGroupSplitPosition::After,
        ) else {
            return false;
        };
        layout.focus_pane(&new_pane_id);
        self.dissolve_ad_hoc_pane_layout();
        self.ad_hoc_pane_layout = Some(layout);
        self.commit_pane_layout_change(&PaneHostKey::AdHoc);
        cx.notify();
        true
    }

    /// Cycles keyboard focus across open split panes (`Cmd+Alt+Right` /
    /// `Cmd+Alt+Left`).
    pub(in crate::app) fn focus_adjacent_session_pane(
        &mut self,
        offset: isize,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.new_session_open
            || self.bot_shell.bot_mode
            || self.settings_open
            || !self.conversation_context_active()
        {
            return false;
        }
        let Some(host) = self.active_pane_host() else {
            return false;
        };
        let Some((pane_ids, focused)) = self
            .pane_layout(&host)
            .map(|layout| (layout.tree.pane_ids(), layout.focused_pane_id.clone()))
        else {
            return false;
        };
        if pane_ids.len() <= 1 {
            return false;
        }
        let current = pane_ids.iter().position(|id| id == &focused).unwrap_or(0);
        let next_index = (current as isize + offset).rem_euclid(pane_ids.len() as isize) as usize;
        self.focus_session_group_pane(&host, &pane_ids[next_index], cx);
        true
    }

    /// Takes one session out of the ad-hoc split (its tab's menu, or its tab
    /// dragged onto the sidebar). The session itself is untouched.
    pub(in crate::app) fn remove_session_from_ad_hoc_split(
        &mut self,
        session_id: &str,
        cx: &mut Context<Self>,
    ) {
        let removed = self
            .ad_hoc_pane_layout
            .as_mut()
            .is_some_and(|layout| layout.remove_session(session_id));
        if !removed {
            return;
        }
        let next_session = self.ad_hoc_pane_layout.as_ref().and_then(|layout| {
            layout
                .focused_session_id()
                .or_else(|| layout.painted_session_ids().into_iter().next())
        });
        self.commit_pane_layout_change(&PaneHostKey::AdHoc);
        self.release_group_session_views(&[session_id.to_string()]);
        if self
            .selected_session_id
            .as_ref()
            .is_some_and(|selected| selected.as_str() == session_id)
            && let Some(next) = next_session.and_then(|id| VibexSessionId::parse(id).ok())
        {
            self.select_session(next, cx);
        }
        cx.notify();
    }

    pub(in crate::app) fn render_session_group_workspace(
        &mut self,
        host: &PaneHostKey,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.ensure_session_group_views(host, cx);
        let Some(pane_layout) = self.pane_layout(host) else {
            return Empty.into_any_element();
        };
        let layout = pane_layout.tree.clone();
        let maximized = pane_layout.maximized_pane_id.clone();
        // Only a group carries an Agent-requested presentation to report.
        let applied_preset = host
            .group_id()
            .and_then(|group_id| self.ui_state.sidebar.organization.group(group_id))
            .filter(|group| group.automatic_layout.is_some())
            .map(|group| group.observed_layout().preset);
        let live_panes = layout.pane_ids();
        let node = match maximized.as_deref() {
            Some(pane_id) => layout
                .find_pane(pane_id)
                .map(|pane| PaneTree::Pane { pane: pane.clone() })
                .unwrap_or(layout),
            None => layout,
        };
        let pane_tree = self.render_session_group_node(host, node, cx);
        // Every pane releases its own borrow once it has been built, so the
        // workspace only has to drop the views of panes the layout no longer
        // has. A maximized workspace still keeps the panes it is not painting:
        // restoring them must not rebuild their conversations from scratch.
        // Another host's views go too: its panes share these ids, and its
        // workspace rebuilds them when it is opened again.
        self.session_group_pane_views
            .retain(|(view_host, pane_id), _| {
                view_host == host && live_panes.iter().any(|live| live == pane_id)
            });
        // The strip's scroll and reveal state belong to the panes too: a pane
        // the layout dropped must not keep its offset alive for the next pane
        // that reuses the id.
        self.session_group_tab_scrolls
            .retain(|pane_id, _| live_panes.iter().any(|live| live == pane_id));
        self.session_group_revealed_tab_ids
            .retain(|pane_id, _| live_panes.iter().any(|live| live == pane_id));
        let feedback = applied_preset.map(|preset| match preset {
            vibex_core::SessionGroupLayoutPreset::Single
            | vibex_core::SessionGroupLayoutPreset::Tabs => locale::text(
                "Tabs · select a session to view it",
                "标签页 · 选择会话查看",
                "分頁 · 選取會話檢視",
            ),
            vibex_core::SessionGroupLayoutPreset::Grid => locale::text(
                "Grid · up to four live conversations",
                "网格 · 最多四个实时会话",
                "網格 · 最多四個即時會話",
            ),
            vibex_core::SessionGroupLayoutPreset::Columns => {
                locale::text("Columns", "分列", "分欄")
            }
            vibex_core::SessionGroupLayoutPreset::LeadAndWorkers => {
                locale::text("Lead and workers", "主 Agent 与协作者", "主 Agent 與協作者")
            }
        });
        let floating_sheets = self.is_floating_sheets_style();
        v_flex()
            .id("session-group-workspace")
            .debug_selector(|| "session-group-workspace".to_string())
            .size_full()
            .min_w_0()
            .min_h_0()
            .when(!floating_sheets, |this| this.bg(cx.theme().background))
            // The group's name, live count and merge action ride the title bar
            // instead of a header here: the band above this workspace was already
            // naming the session, and two headers stacked on top of each other
            // cost the conversation a row without saying anything new.
            .when_some(feedback, |workspace, feedback| {
                workspace.child(
                    div()
                        .flex_none()
                        .px_3()
                        .py_1()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(feedback),
                )
            })
            .child(div().flex_1().min_h_0().min_w_0().child(pane_tree))
            .into_any_element()
    }

    /// The counts a team header shows distinguish review, collected results,
    /// accepted tasks, failure and cancellation.
    ///
    /// It is built from the authoritative task phases of the group's own
    /// members, so a pane that is merely streaming tokens does not inflate
    /// "running" and a request waiting in a hidden tab is never invisible.
    pub(in crate::app) fn render_session_group_team_status(
        &self,
        group: &SessionGroupUiState,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut status = vibex_desktop_model::SessionGroupTeamStatus::default();
        for id in &group.member_session_ids {
            status.record(
                self.delegated_tree.get(id),
                self.registered_session(id)
                    .map(|session| session.state)
                    .unwrap_or(AgentSessionState::Idle),
            );
        }
        [
            (
                status.running,
                locale::text("running", "运行中", "執行中"),
                cx.theme().muted_foreground,
            ),
            (
                status.waiting,
                locale::text("waiting for you", "等待用户", "等待使用者"),
                cx.theme().warning,
            ),
            (
                status.review,
                locale::text("awaiting review", "等待主 Agent 审阅", "等待主 Agent 審閱"),
                cx.theme().muted_foreground,
            ),
            (
                status.results_ready,
                locale::text("results ready", "结果待回收", "結果待回收"),
                cx.theme().muted_foreground,
            ),
            (
                status.completed,
                locale::text("confirmed", "已确认", "已確認"),
                cx.theme().muted_foreground,
            ),
            (
                status.failed,
                locale::text("failed", "失败", "失敗"),
                cx.theme().danger,
            ),
            (
                status.cancelled,
                locale::text("cancelled", "已取消", "已取消"),
                cx.theme().muted_foreground,
            ),
        ]
        .into_iter()
        .filter(|(count, _, _)| *count > 0)
        .map(|(count, label, color)| {
            div()
                .flex_none()
                .text_xs()
                .text_color(color)
                .child(format!("{count} {label}"))
                .into_any_element()
        })
        .collect()
    }

    /// The cached view that renders one group pane.
    ///
    /// Created on first use and kept while the layout has the pane, so a pane's
    /// element tree survives a frame that did not touch it: a repaint caused by
    /// one pane's animation, or by the workbench's own chrome, no longer rebuilds
    /// the other panes' conversations and composers.
    pub(in crate::app) fn session_group_pane_view(
        &mut self,
        host: &PaneHostKey,
        pane_id: &str,
        cx: &mut Context<Self>,
    ) -> Entity<SessionGroupPaneView> {
        let key = (host.clone(), pane_id.to_string());
        if let Some(view) = self.session_group_pane_views.get(&key) {
            return view.clone();
        }
        let workbench = cx.entity();
        let view = cx
            .new(|cx| SessionGroupPaneView::new(&workbench, host.clone(), pane_id.to_string(), cx));
        self.session_group_pane_views.insert(key, view.clone());
        view
    }

    pub(in crate::app) fn render_session_group_node(
        &mut self,
        host: &PaneHostKey,
        node: PaneTree,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match node {
            PaneTree::Pane { pane } => {
                let multi_pane_sheets = self.is_floating_sheets_style()
                    && self
                        .pane_layout(host)
                        .is_some_and(|l| l.tree.pane_count() > 1 && l.maximized_pane_id.is_none());
                let (at_top, at_bottom, at_left, at_right) = if multi_pane_sheets {
                    self.pane_layout(host)
                        .map(|l| pane_outer_edges(&l.tree, &pane.id))
                        .unwrap_or((true, true, true, true))
                } else {
                    (true, true, true, true)
                };
                let half_gap = FLOATING_SHEET_GAP * 0.5;
                let pane_view = self.session_group_pane_view(host, &pane.id, cx);
                // Keep `SessionGroupPaneView` as a regular retained view rather
                // than `.cached()` so `gpui-fast`'s `splice_layout` can splice
                // its dynamic-height (non-cached) `ComposerView` and `.cached()`
                // `TimelineSurfaceView` without rebuilding the pane on every
                // cursor blink or animation frame.
                div()
                    .size_full()
                    .min_w_0()
                    .min_h_0()
                    .when(multi_pane_sheets, |this| {
                        this.pt(px(if at_top { 0.0 } else { half_gap }))
                            .pb(px(if at_bottom { 0.0 } else { half_gap }))
                            .pl(px(if at_left { 0.0 } else { half_gap }))
                            .pr(px(if at_right { 0.0 } else { half_gap }))
                    })
                    .child(pane_view)
                    .into_any_element()
            }
            PaneTree::Split {
                id,
                direction,
                children,
                sizes,
            } => {
                let weak = cx.weak_entity();
                let resize_id = id.clone();
                let split_id = id.clone();
                let resize_host = host.clone();
                let mut split = match direction {
                    vibex_desktop_model::SplitDirection::Horizontal => h_resizable(id),
                    vibex_desktop_model::SplitDirection::Vertical => v_resizable(id),
                }
                .on_resize(move |state, _, cx| {
                    let values = state
                        .read(cx)
                        .sizes()
                        .iter()
                        .map(|size| size.as_f32())
                        .collect::<Vec<_>>();
                    let total = values.iter().sum::<f32>();
                    if total <= 0.0 {
                        return;
                    }
                    let normalized = values
                        .into_iter()
                        .map(|value| {
                            ((value / total) * f32::from(SESSION_GROUP_SPLIT_SCALE as u16)).round()
                                as u16
                        })
                        .collect::<Vec<_>>();
                    let _ = weak.update(cx, |this, cx| {
                        let Some(layout) = this.pane_layout_mut(&resize_host) else {
                            return;
                        };
                        if layout.tree.resize_split(&resize_id, normalized) {
                            this.commit_pane_layout_change(&resize_host);
                            cx.notify();
                        }
                    });
                });
                let children_len = children.len();
                for (index, child) in children.into_iter().enumerate() {
                    let ratio = sizes
                        .get(index)
                        .copied()
                        .map(split_share)
                        .unwrap_or(0.5)
                        .clamp(0.05, 0.95);
                    split = split.child(
                        resizable_panel()
                            .size(px(600.0 * ratio))
                            .size_range(px(160.0)..gpui::Pixels::MAX)
                            .child(self.render_session_group_node(host, child, cx)),
                    );
                }
                // Every divider in this split gets a guard band in front of it.
                // The bands are painted after the group, so they share its
                // containing block and can be placed from the shares the layout
                // already stores.
                let mut guards = Vec::new();
                let total = sizes.iter().copied().map(f32::from).sum::<f32>();
                if total > 0.0 && children_len > 1 {
                    let mut before = 0.0;
                    for index in 0..children_len - 1 {
                        before += f32::from(sizes.get(index).copied().unwrap_or(0));
                        guards.push(session_group_split_guard(
                            &split_id,
                            index,
                            before / total,
                            direction,
                        ));
                    }
                }
                div()
                    .relative()
                    .size_full()
                    .min_w_0()
                    .min_h_0()
                    .child(split)
                    .children(guards)
                    .into_any_element()
            }
        }
    }

    pub(in crate::app) fn render_session_group_pane(
        &mut self,
        host: &PaneHostKey,
        pane: Pane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(layout) = self.pane_layout(host) else {
            return Empty.into_any_element();
        };
        let at_pane_limit =
            layout.tree.pane_count() >= vibex_desktop_model::SESSION_GROUP_PANE_LIMIT;
        let has_multiple_unmaximized_panes =
            layout.tree.pane_count() > 1 && layout.maximized_pane_id.is_none();
        // The focused pane is the one whose *active* session the sidebar
        // selected. Deriving it from the pane's whole tab list would light up a
        // pane whose visible conversation is a different tab.
        let active_session_id = pane.active_session_id.clone();
        let focused = self
            .selected_session_id
            .as_ref()
            .is_some_and(|selected| active_session_id.as_deref() == Some(selected.as_str()));
        let pane_id = pane.id.clone();
        let drop_region = cx
            .has_active_drag()
            .then_some(self.session_group_pane_drop_target.as_ref())
            .flatten()
            .filter(|target| target.pane_id == pane_id)
            .map(|target| target.region);

        let tabs = pane
            .session_ids
            .iter()
            .filter_map(|session_id| {
                let session = self.registered_session(session_id)?;
                // The tab shows the Agent the session's view runs, so a session
                // whose runtime the user switched does not fall back to the
                // Agent it was created with.
                let agent_id = self
                    .session_desired_agent_id(session_id)
                    .cloned()
                    .unwrap_or_else(|| session.agent_id.clone());
                // The tab answers its session the way the row does: one
                // projection, so a session parked on the user asks there too.
                let display_state = self.sidebar_session_row_state(session);
                Some(SessionGroupTabState {
                    session_id: session_id.clone(),
                    title: session.title.clone(),
                    agent_id: agent_id.as_str().to_string(),
                    display_state,
                    auto_continue_enabled: self.auto_continue_enabled_for(session_id),
                    // Unread means "finished while you were looking elsewhere",
                    // so the selection clears it exactly as it does for the row.
                    has_unread_completion: self
                        .selected_session_id
                        .as_ref()
                        .map(VibexSessionId::as_str)
                        != Some(session_id.as_str())
                        && !session_display_state_suppresses_unread(display_state)
                        && self
                            .unread_agent_completion_session_ids
                            .contains(session_id.as_str()),
                })
            })
            .collect::<Vec<_>>();
        // The strip is the preview panel's strip with session tabs in it: same
        // height, same horizontal scroll, same drag-to-reorder. A group pane can
        // hold more tabs than fit, and the tabs are the only way to reach the
        // ones the pane is not showing, so the strip has to scroll rather than
        // clip them.
        let tab_scroll = self
            .session_group_tab_scrolls
            .entry(pane_id.clone())
            .or_default()
            .clone();
        if let Some(active) = active_session_id.as_ref() {
            if self.session_group_revealed_tab_ids.get(&pane_id) != Some(active)
                && let Some(index) = pane.session_ids.iter().position(|id| id == active)
            {
                tab_scroll.scroll_to_item(index);
                self.session_group_revealed_tab_ids
                    .insert(pane_id.clone(), active.clone());
            }
        } else {
            self.session_group_revealed_tab_ids.remove(&pane_id);
        }
        // The whole strip lights up while a tab would merge into it, exactly
        // like the preview strip: the tabs themselves are the drop zone.
        let tab_group_drop_active = cx.has_active_drag()
            && self
                .session_group_pane_drop_target
                .as_ref()
                .is_some_and(|target| {
                    target.pane_id == pane_id
                        && target.region == SessionGroupPaneDropRegion::TabGroup
                });
        // A pane always offers a split: a pane with more than one tab moves the
        // tab into the new pane, and a pane with one tab opens an empty pane
        // beside it. That is what lets a workspace grow past two panes.
        let strip_pane_id = pane_id.clone();
        let tab_strip = h_flex()
            .id(format!("session-group-tabs-{pane_id}"))
            .flex_none()
            .h(px(36.0))
            .min_w_0()
            .items_center()
            .overflow_hidden()
            // The strip draws no bottom border. A border owns a layout row,
            // and the strip paints its plate across that row, so the selected
            // tab stopped one pixel short of the pane and a hairline of plate
            // cut it off from the content it opens into. The drag-over cue is
            // an overlay instead, so lighting it up still moves nothing.
            .bg(if tab_group_drop_active {
                cx.theme().primary.opacity(0.10)
            } else {
                theme::tab_strip_plate(cx.theme())
            })
            .on_drag_move(cx.listener(
                move |this, event: &DragMoveEvent<SessionGroupTabDrag>, _, cx| {
                    if !event.bounds.contains(&event.event.position) {
                        return;
                    }
                    let next = SessionGroupPaneDropTarget {
                        pane_id: strip_pane_id.clone(),
                        region: SessionGroupPaneDropRegion::TabGroup,
                    };
                    if this.session_group_pane_drop_target.as_ref() != Some(&next)
                        || this.session_group_tab_drop_target.is_some()
                    {
                        this.session_group_pane_drop_target = Some(next);
                        this.session_group_tab_drop_target = None;
                        cx.notify();
                    }
                },
            ));
        // Tabs are collected first: the bar takes whole `Tab` values, and the
        // per-tab state below decides what each one shows.
        let active_index = active_session_id
            .as_ref()
            .and_then(|active| tabs.iter().position(|tab| &tab.session_id == active));
        let mut tab_items: Vec<Tab> = Vec::with_capacity(tabs.len());
        for tab in tabs {
            let SessionGroupTabState {
                session_id,
                title,
                agent_id,
                display_state,
                auto_continue_enabled,
                has_unread_completion,
            } = tab;
            // The title carries the run the way a sidebar row's does: the same
            // sweep, at the same pace and spread, so the two surfaces read as
            // one state in two places. Only a tab that is actually generating
            // takes the animation; every other tab keeps static text that asks
            // for no frames. The sweep also yields to the timeline's frame
            // gate, so a late workbench stops every running label together
            // rather than keeping one surface at the display refresh.
            let title_element: AnyElement = if display_state == AgentSessionState::Running
                && self.live_label_frame_gate.animating()
            {
                ShimmerText::new(title.clone())
                    .id(format!("session-group-tab-title-{session_id}"))
                    .duration(TIMELINE_SHIMMER_SWEEP)
                    .spread(TIMELINE_SHIMMER_SPREAD)
                    .into_any_element()
            } else {
                title.clone().into_any_element()
            };
            // The trailing slot is the sidebar's status column in miniature, and
            // it now asks the same question the row does: the attention glyph
            // while the Agent is parked on the user, the row's own mark while
            // the session is working — and nothing at all once it has settled,
            // exactly as the drawer's row reports its hour instead of an idle
            // dot. The unread dot and the failure dot are the column's other
            // lanes, so a single slot keeps their order: unread first, then the
            // failure.
            let status_mark: AnyElement = if let Some(mark) = sidebar_session_state_mark(
                "session-group-tab",
                session_id.as_str(),
                display_state,
                auto_continue_enabled,
                has_unread_completion,
                self.strings().sidebar_needs_input,
                cx,
            ) {
                mark
            } else if has_unread_completion {
                div()
                    .id(SharedString::from(format!(
                        "session-group-tab-unread-{session_id}"
                    )))
                    .size(px(7.0))
                    .flex_none()
                    .rounded_full()
                    .bg(cx.theme().primary)
                    .into_any_element()
            } else if display_state == AgentSessionState::Error {
                sidebar_status_dot(cx.theme().danger)
            } else {
                // A settled tab keeps the slot empty rather than drawing a dot:
                // `session_status_mark_for` would answer `Idle` with one, which
                // is the mark the row deliberately withholds.
                div().into_any_element()
            };
            let selected = active_session_id.as_deref() == Some(session_id.as_str());
            let click_entity = cx.weak_entity();
            let click_host = host.clone();
            let click_pane_id = pane_id.clone();
            let click_session_id = session_id.clone();
            // The reorder target is the tab the pointer is over, so the dragged
            // tab lands before or after it depending on which half it left.
            let reorder_pane_id = pane_id.clone();
            let reorder_target_id = session_id.clone();
            let drop_host = host.clone();
            let drop_pane_id = pane_id.clone();
            let drag_entity = cx.weak_entity();
            // A folder `Tab` draws the plate and the separator; the tab keeps
            // its agent mark, its title and its status column, plus the drag
            // and drop that reorder the strip.
            // The active tab only brightens its label. The pane that holds the
            // keyboard is marked by the frame around it — the way an active pane
            // is drawn in a terminal multiplexer — and the strip keeps no accent
            // bar of its own.
            let tab_holds_focus = focused && selected;
            let tab_element = Tab::new()
                .selected(selected)
                .min_w_0()
                .text_xs()
                .when(tab_holds_focus, |this| {
                    this.text_color(cx.theme().foreground)
                })
                .child(
                    h_flex()
                        .id(format!("session-group-tab-{session_id}"))
                        .min_w_0()
                        .items_center()
                        .gap_1()
                        .cursor_pointer()
                        .child(sidebar_agent_logo(&agent_id, selected, cx))
                        .child(div().min_w_0().truncate().child(title_element))
                        .child(status_mark)
                        .on_click(move |_, _, cx| {
                            let _ = click_entity.update(cx, |this, cx| {
                                this.focus_session_group_tab(
                                    &click_host,
                                    &click_pane_id,
                                    &click_session_id,
                                    cx,
                                )
                            });
                        })
                        .on_drag_move(cx.listener(
                            move |this, event: &DragMoveEvent<SessionGroupTabDrag>, _, cx| {
                                let drag = event.drag(cx);
                                if !event.bounds.contains(&event.event.position) {
                                    return;
                                }
                                let next = (drag.session_id != reorder_target_id).then_some(
                                    SessionGroupTabDropTarget {
                                        pane_id: reorder_pane_id.clone(),
                                        session_id: reorder_target_id.clone(),
                                        after: event.event.position.x >= event.bounds.center().x,
                                    },
                                );
                                if this.session_group_tab_drop_target != next {
                                    this.session_group_tab_drop_target = next;
                                    this.session_group_pane_drop_target =
                                        Some(SessionGroupPaneDropTarget {
                                            pane_id: reorder_pane_id.clone(),
                                            region: SessionGroupPaneDropRegion::TabGroup,
                                        });
                                    cx.notify();
                                }
                            },
                        ))
                        .on_drop(cx.listener(move |this, drag: &SessionGroupTabDrag, _, cx| {
                            // A tab only reorders within its own host's strips.
                            if this.refuse_cross_host_tab_drop(drag, &drop_host, cx) {
                                return;
                            }
                            this.session_group_pane_drop_target = None;
                            this.session_group_tab_removal_active = false;
                            // A tab is always a landing slot for the strip it lives
                            // in, so a drop on one never falls through to the pane:
                            // it either lands next to this tab or, with no resolved
                            // slot, at the end of this pane.
                            let target = this
                                .session_group_tab_drop_target
                                .take()
                                .filter(|target| target.pane_id == drop_pane_id);
                            if let Some(target) = target {
                                this.reorder_session_group_tab(
                                    &drop_host,
                                    &target.pane_id,
                                    &drag.session_id,
                                    &target.session_id,
                                    target.after,
                                    cx,
                                );
                            } else {
                                this.drop_session_group_tab(
                                    &drop_host,
                                    &drop_pane_id,
                                    &drag.session_id,
                                    SessionGroupPaneDropRegion::TabGroup,
                                    cx,
                                );
                            }
                        }))
                        .on_drag(
                            SessionGroupTabDrag {
                                host: host.clone(),
                                session_id: session_id.clone(),
                                label: title.clone().into(),
                                agent_id: agent_id.clone(),
                            },
                            move |drag, _, _, cx| {
                                // A fresh drag starts with no target: the previous
                                // drag's hover must not decide where this one lands.
                                let _ = drag_entity.update(cx, |this, cx| {
                                    this.session_group_tab_drop_target = None;
                                    this.session_group_pane_drop_target = None;
                                    this.session_group_tab_removal_active = false;
                                    cx.notify();
                                });
                                cx.new(|_| drag.clone())
                            },
                        )
                        .context_menu({
                            let menu_entity = cx.weak_entity();
                            let menu_host = host.clone();
                            let menu_pane_id = pane_id.clone();
                            let menu_session_id = session_id.clone();
                            move |menu, _window, cx| {
                                let at_pane_limit = menu_entity
                                    .read_with(cx, |this, _| {
                                        this.pane_layout(&menu_host).is_some_and(|layout| {
                                            layout.tree.pane_count()
                                                >= vibex_desktop_model::SESSION_GROUP_PANE_LIMIT
                                        })
                                    })
                                    .unwrap_or(false);
                                let split_entity = menu_entity.clone();
                                let split_host = menu_host.clone();
                                let split_pane_id = menu_pane_id.clone();
                                let split_session_id = menu_session_id.clone();
                                let down_entity = menu_entity.clone();
                                let down_host = menu_host.clone();
                                let down_pane_id = menu_pane_id.clone();
                                let down_session_id = menu_session_id.clone();
                                let leave_entity = menu_entity.clone();
                                let leave_group_id = menu_host.group_id().map(str::to_string);
                                let leave_session_id = menu_session_id.clone();
                                // The split items act on whichever host the
                                // tab lives in — a group or the ad-hoc split —
                                // through the same pane gestures. Leaving is
                                // per host: a group member leaves the group,
                                // an ad-hoc tab leaves the split.
                                let leave_label = if leave_group_id.is_some() {
                                    locale::text(
                                        "Remove from session group",
                                        "移出会话组",
                                        "移出會話組",
                                    )
                                } else {
                                    locale::text("Remove from split", "移出分屏", "移出分割")
                                };
                                menu.item(
                                    PopupMenuItem::new(locale::text(
                                        "Split right",
                                        "向右分屏",
                                        "向右分割",
                                    ))
                                    .icon(sidebar_icon("icons/vibex/chevrons-right.svg"))
                                    .disabled(at_pane_limit)
                                    .on_click(
                                        move |_, _, cx| {
                                            let _ = split_entity.update(cx, |this, cx| {
                                                this.drop_session_group_tab(
                                                    &split_host,
                                                    &split_pane_id,
                                                    &split_session_id,
                                                    SessionGroupPaneDropRegion::Right,
                                                    cx,
                                                )
                                            });
                                        },
                                    ),
                                )
                                .item(
                                    PopupMenuItem::new(locale::text(
                                        "Split down",
                                        "向下分屏",
                                        "向下分割",
                                    ))
                                    .icon(sidebar_icon("icons/vibex/chevrons-down-up.svg"))
                                    .disabled(at_pane_limit)
                                    .on_click(
                                        move |_, _, cx| {
                                            let _ = down_entity.update(cx, |this, cx| {
                                                this.drop_session_group_tab(
                                                    &down_host,
                                                    &down_pane_id,
                                                    &down_session_id,
                                                    SessionGroupPaneDropRegion::Bottom,
                                                    cx,
                                                )
                                            });
                                        },
                                    ),
                                )
                                .separator()
                                .item(
                                    PopupMenuItem::new(leave_label)
                                        .icon(sidebar_icon("icons/vibex/layers.svg"))
                                        .on_click(move |_, _, cx| {
                                            let _ = leave_entity.update(cx, |this, cx| {
                                                match leave_group_id.as_deref() {
                                                    Some(group_id) => this
                                                        .remove_session_from_group_from_menu(
                                                            group_id,
                                                            &leave_session_id,
                                                            cx,
                                                        ),
                                                    None => this.remove_session_from_ad_hoc_split(
                                                        &leave_session_id,
                                                        cx,
                                                    ),
                                                }
                                            });
                                        }),
                                )
                            }
                        }),
                );

            tab_items.push(tab_element);
        }
        let tab_strip = tab_strip
            .child(
                TabBar::new(format!("session-group-tab-bar-{pane_id}"))
                    .folder()
                    .h_full()
                    .flex_1()
                    .min_w_0()
                    .max_width(px(200.0))
                    .bg(cx.theme().transparent)
                    .track_scroll(&tab_scroll)
                    .when_some(active_index, |bar, index| bar.selected_index(index))
                    .children(tab_items),
            )
            // The drop cue is painted over the strip's bottom edge, not as a
            // border, so it costs the tabs no height.
            .when(tab_group_drop_active, |this| {
                this.child(tab_strip_drop_cue(cx.theme().primary.opacity(0.60)))
            });

        // A pane the workspace paints always renders its conversation. The
        // live-pane budget belongs to automatic presentations, never to this
        // decision: gating content on it made the pane that had just lost the
        // keyboard fall back to a "select this pane" placeholder while the
        // focused pane showed its own — a conversation that vanished on blur
        // and came back on click. Focus travels with the composer, the find bar
        // and the terminal's own frame below; it does not decide whether the
        // transcript is painted.
        let content = match active_session_id.as_deref() {
            Some(session_id) => {
                self.render_session_group_pane_content(session_id, focused, window, cx)
            }
            // An empty pane offers the two ways to fill it: drop a session on
            // it, or start one here in the pane's own place.
            None => v_flex()
                .flex_1()
                .min_h_0()
                .items_center()
                .justify_center()
                .gap_2()
                .px_3()
                .text_xs()
                .text_center()
                .text_color(cx.theme().muted_foreground)
                .child(locale::text(
                    "Drop a session here",
                    "将会话拖到这里",
                    "將會話拖到這裡",
                ))
                .child(
                    Button::new(format!("session-group-pane-new-chat-{pane_id}"))
                        .small()
                        .ghost()
                        .icon(IconName::Plus)
                        .label(locale::text(
                            "New chat here",
                            "在这里新建会话",
                            "在這裡建立會話",
                        ))
                        .on_click(cx.listener({
                            let host = host.clone();
                            let pane_id = pane_id.clone();
                            move |this, _, window, cx| {
                                this.open_new_session_in_pane(&host, &pane_id, window, cx);
                            }
                        })),
                )
                .into_any_element(),
        };

        let floating_sheets = self.is_floating_sheets_style();
        let multi_pane_sheets = floating_sheets && has_multiple_unmaximized_panes;
        let is_dark = cx.theme().is_dark();
        let sheet_border = theme::sheet_border_color(&self.ui_state.appearance, focused, is_dark);
        let pane_bg = if multi_pane_sheets {
            theme::sheet_surface(is_dark)
        } else if floating_sheets {
            gpui::transparent_black()
        } else {
            cx.theme().background
        };
        let mut pane_element = v_flex()
            .id(format!("session-group-pane-{pane_id}"))
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .bg(pane_bg)
            // The frame is a card edge, not a second divider. A split stacks
            // three hairlines on one seam — this pane's border, its neighbour's
            // and the resize handle's line — so the resting weight is a third
            // of the authored `border` and the seam reads as one hairline. The
            // selected pane is marked inside its content, where the keyboard
            // goes — a composer wears the focus ring, a terminal its own
            // window's frame — so this frame only answers the pointer.
            .border_1()
            .border_color(if multi_pane_sheets {
                sheet_border
            } else {
                session_group_pane_frame(cx.theme().border, SESSION_GROUP_PANE_FRAME_REST_WEIGHT)
            })
            .when(multi_pane_sheets, |this| {
                this.rounded(px(FLOATING_SHEET_RADIUS))
                    .when(!is_dark, |card| card.shadow_xs())
            })
            .when(!multi_pane_sheets, |this| {
                this.hover(|style| {
                    style.border_color(session_group_pane_frame(
                        cx.theme().border,
                        SESSION_GROUP_PANE_FRAME_HOVER_WEIGHT,
                    ))
                })
            })
            .when(!focused, |this| {
                // Focus the pane on the way down. The event keeps propagating so
                // a tab in a pane that does not hold the keyboard can still
                // start a drag; stopping it here made those tabs undraggable.
                this.capture_any_mouse_down(cx.listener({
                    let host = host.clone();
                    let pane_id = pane_id.clone();
                    move |this, _: &gpui::MouseDownEvent, _, cx| {
                        this.focus_session_group_pane(&host, &pane_id, cx);
                    }
                }))
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener({
                    let host = host.clone();
                    let pane_id = pane_id.clone();
                    move |this, _, _, cx| {
                        this.focus_session_group_pane(&host, &pane_id, cx);
                    }
                }),
            )
            .on_drag_move(cx.listener({
                let host = host.clone();
                let pane_id = pane_id.clone();
                move |this, event: &DragMoveEvent<SessionGroupTabDrag>, _, cx| {
                    let session_id = event.drag(cx).session_id.clone();
                    this.track_session_group_pane_drop(
                        &host,
                        &pane_id,
                        Some(session_id.as_str()),
                        event.bounds,
                        event.event.position,
                        cx,
                    );
                }
            }))
            // A session dragged in from the sidebar is the way a pane that holds
            // one tab still grows the workspace: it joins the group and lands
            // where it was dropped.
            .on_drag_move(cx.listener({
                let host = host.clone();
                let pane_id = pane_id.clone();
                move |this, event: &DragMoveEvent<SidebarSessionDrag>, _, cx| {
                    this.track_session_group_pane_drop(
                        &host,
                        &pane_id,
                        None,
                        event.bounds,
                        event.event.position,
                        cx,
                    );
                }
            }))
            .on_drop(cx.listener({
                let host = host.clone();
                let pane_id = pane_id.clone();
                move |this, drag: &SidebarSessionDrag, window, cx| {
                    let target = this.session_group_pane_drop_target.take();
                    let region = target
                        .filter(|target| target.pane_id == pane_id)
                        .map(|target| target.region)
                        .unwrap_or(SessionGroupPaneDropRegion::TabGroup);
                    if this.drop_sidebar_session_on_group_pane(
                        &host,
                        &pane_id,
                        drag.session_id.as_str(),
                        &drag.session_ids,
                        region,
                        cx,
                    ) == SidebarPaneDropOutcome::PaneLimitReached
                    {
                        hint_layer::push_if_mounted(
                            window,
                            hint_notification(
                                NotificationType::Info,
                                ad_hoc_split_pane_limit_notice(),
                            )
                            .id::<AdHocSplitPaneLimitNotification>()
                            .autohide(true),
                            cx,
                        );
                    }
                    cx.stop_propagation();
                }
            }))
            .on_drop(cx.listener({
                let host = host.clone();
                let pane_id = pane_id.clone();
                move |this, drag: &SessionGroupTabDrag, _, cx| {
                    // A drag from another host is refused inside; see
                    // `refuse_cross_host_tab_drop` for where a tab may land.
                    this.drop_session_group_tab_drag_on_pane(drag, &host, &pane_id, cx);
                    cx.stop_propagation();
                }
            }))
            .child(tab_strip)
            .child(content);
        let suppress_split_overlay = at_pane_limit
            && matches!(
                drop_region,
                Some(SessionGroupPaneDropRegion::Right | SessionGroupPaneDropRegion::Bottom)
            );
        if let Some(region) = drop_region
            && region != SessionGroupPaneDropRegion::TabGroup
            && !suppress_split_overlay
        {
            pane_element = pane_element.child(session_group_drop_overlay(region, cx));
        }
        pane_element.into_any_element()
    }

    pub(in crate::app) fn render_session_group_pane_content(
        &mut self,
        session_id: &str,
        focused: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Ok(pane_session_id) = VibexSessionId::parse(session_id) else {
            return Empty.into_any_element();
        };
        let Some(pane_session) = self.registered_session(pane_session_id.as_str()).cloned() else {
            return Empty.into_any_element();
        };
        if self
            .session_popouts
            .is_project_session_open(&pane_session_id)
        {
            return self.render_popped_out_session_placeholder(
                super::session_popout::SessionPopoutTarget::ProjectSession(pane_session_id),
                cx,
            );
        }
        // A terminal-mode session has no timeline: the Agent owns its own
        // interface inside the PTY. The pane draws that page — the same one the
        // single-session column draws — instead of an empty conversation and a
        // composer over it. This branch owns the whole pane, so it returns
        // before the timeline borrow the conversation path needs.
        if pane_session.is_terminal() {
            let popout_trigger = self.render_project_popout_corner_trigger(&pane_session_id, cx);
            return div()
                .relative()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .overflow_hidden()
                .child(self.render_session_terminal_page_for_session(
                    pane_session,
                    focused,
                    // A pane draws its selection in the terminal's own frame;
                    // the single-session page has no pane to mark.
                    focused,
                    window,
                    cx,
                ))
                .when_some(popout_trigger, |this, trigger| this.child(trigger))
                .into_any_element();
        }
        if let Some(error) = self.session_group_view_errors.get(session_id).cloned() {
            let session_id = session_id.to_string();
            return v_flex()
                .flex_1()
                .min_h_0()
                .p_3()
                .gap_2()
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(locale::localize_error_message(&error)),
                )
                .child(
                    Button::new(format!("session-group-retry-{session_id}"))
                        .small()
                        .secondary()
                        .label(locale::text(
                            "Reload conversation",
                            "重新加载会话",
                            "重新載入會話",
                        ))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Ok(session_id) = VibexSessionId::parse(&session_id) {
                                this.load_session_group_view(&session_id, true, cx);
                            }
                        })),
                )
                .into_any_element();
        }
        // A pane renders its own session's view, full stop. Focus only decides
        // where the keyboard goes; it never decides which conversation a pane
        // shows. Borrowing the pane's own view is what makes that true even
        // while another pane owns the selection.
        // The workspace hands every pane's view back through one weighed
        // release once the whole tree is built, so a pane borrows its own view
        // without re-weighing either side: weighing here walked the previously
        // borrowed view's whole timeline, summed the store and rebuilt the
        // pinned set once per pane, per frame.
        let had_view = self.borrow_session_view_unweighed(&pane_session_id);
        if !had_view && self.timeline.session_id.as_ref() != Some(&pane_session_id) {
            // The view exists but its timeline was never loaded. Ask for it and
            // show the loading surface until it lands. Queue the fetch before
            // stamping `timeline.session_id` so `load_session_group_view` does
            // not treat the placeholder view as already loaded.
            self.agent_loading = true;
            self.ensure_session_group_view_loaded(&pane_session_id, cx);
            self.timeline.session_id = Some(pane_session_id.clone());
        } else if self.agent_loading
            && self.timeline_load_updates.upgrade().is_none()
            && !self
                .session_group_view_loads
                .contains(pane_session_id.as_str())
        {
            self.ensure_session_group_view_loaded(&pane_session_id, cx);
        }
        if self.timeline.session_id.is_none() {
            self.timeline.session_id = Some(pane_session_id.clone());
        }
        if focused {
            self.prune_elicitation_forms(cx);
        }
        let conversation = self.render_agent_workbench_for(false, window, cx);
        // The find bar belongs to the focused pane alone: it searches the
        // conversation that pane shows, and this is where that pane's view is
        // the borrowed one. Rendering it in every pane would search the same
        // timeline twice and put two live inputs on screen for one query.
        let conversation_find = focused.then(|| self.render_conversation_find(cx)).flatten();
        // The composer is part of this pane's view, so it has to be built while
        // that view is still borrowed. The borrow itself is handed back by the
        // workspace once every pane has rendered, not here: re-borrowing the
        // primary between panes would store and reload a view per pane for
        // nothing.
        let composer = self
            .ensure_composer_view(Some(&pane_session_id), focused, focused, cx)
            .into_any_element();
        let pane_body = self.session_group_pane_with_composer(
            conversation,
            conversation_find,
            composer,
            window,
            cx,
        );
        let popout_trigger = self.render_project_popout_corner_trigger(&pane_session_id, cx);
        div()
            .relative()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .child(pane_body)
            .when_some(popout_trigger, |this, trigger| this.child(trigger))
            .into_any_element()
    }

    /// Puts a pane's own composer under its conversation.
    ///
    /// The composer is built by the caller, while that pane's view is borrowed,
    /// so it reads the pane's own textarea, attachments, queued messages and
    /// runtime controls. Only the focused pane's composer is enabled: a pane
    /// that does not hold the keyboard shows its session's draft but cannot be
    /// typed into until it is clicked.
    ///
    /// `conversation_find` is the focused pane's find bar, if find is open. It
    /// sits between the conversation and the composer, exactly where the
    /// single-session workbench puts it, so the bar that searches a pane is
    /// visibly the one that belongs to that pane.
    pub(in crate::app) fn session_group_pane_with_composer(
        &mut self,
        content: AnyElement,
        conversation_find: Option<AnyElement>,
        composer: AnyElement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let _ = window;
        // The pane's rail spans the pane, composer and all: a pane whose plan
        // panel grows must not move the ticks beside its own conversation.
        let rail = self.render_session_pane_rail(cx);
        // Mirror single-session workbench expansion: when this pane's own
        // composer (or terminal) is expanded, collapse its conversation slot so
        // the expanded composer fills only this pane.
        let composer_fullscreen = if self.composer_terminal_mode {
            self.composer_terminal_expanded
        } else {
            self.composer_expanded
        };
        v_flex()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .child(
                div()
                    .when(!composer_fullscreen, |this| this.flex_1())
                    .when(composer_fullscreen, |this| this.h_0().flex_none())
                    .min_h_0()
                    .min_w_0()
                    .overflow_hidden()
                    .child(content),
            )
            .when_some(conversation_find, |this, find| this.child(find))
            .child(composer)
            .when_some(rail, |this, rail| this.child(rail))
            .into_any_element()
    }

    /// Gives every painted pane a complete view; hidden tabs load their
    /// timelines only when selected.
    ///
    /// A session only has a timeline once something asked for it. Without this
    /// pass the workspace would show one complete conversation beside panes
    /// stuck on their loading state. The set is the painted panes, not the
    /// presentation's live budget, so a pane keeps its view when the keyboard
    /// moves to a sibling and the renderer never has to fall back to the
    /// "select this pane" placeholder.
    pub(in crate::app) fn ensure_session_group_views(
        &mut self,
        host: &PaneHostKey,
        cx: &mut Context<Self>,
    ) {
        let Some(layout) = self.pane_layout(host) else {
            return;
        };
        let members = layout.painted_session_ids();
        // Every split's sessions that this workspace does not paint give their
        // views back: the groups' members and the ad-hoc split's tabs alike.
        let ad_hoc_session_ids = self
            .ad_hoc_pane_layout
            .as_ref()
            .map(|layout| layout.tree.ordered_session_ids())
            .unwrap_or_default();
        let hidden: Vec<String> = self
            .ui_state
            .sidebar
            .organization
            .groups
            .values()
            .flat_map(|group| group.member_session_ids.iter())
            .chain(ad_hoc_session_ids.iter())
            .filter(|id| {
                !members.contains(id)
                    && self
                        .view_session_id
                        .as_ref()
                        .is_none_or(|borrowed| borrowed.as_str() != *id)
            })
            .cloned()
            .collect();
        for id in hidden {
            self.forget_session_view(&id);
        }
        for member_id in &members {
            // A terminal pane draws its PTY, not a timeline, so materializing a
            // conversation for it would fetch an empty history and keep an
            // unused view resident.
            if self
                .registered_session(member_id)
                .is_some_and(AgentSession::is_terminal)
            {
                continue;
            }
            let Ok(session_id) = VibexSessionId::parse(member_id) else {
                continue;
            };
            self.ensure_session_view(&session_id);
        }
        for member_id in members {
            if self
                .registered_session(&member_id)
                .is_some_and(AgentSession::is_terminal)
            {
                continue;
            }
            let Ok(session_id) = VibexSessionId::parse(&member_id) else {
                continue;
            };
            self.ensure_session_group_view_loaded(&session_id, cx);
        }
    }

    /// Loads one session's authoritative timeline unless its view already has
    /// one and no refetch is pending.
    pub(in crate::app) fn ensure_session_group_view_loaded(
        &mut self,
        session_id: &VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        self.load_session_group_view(session_id, false, cx);
    }

    /// Loads one session's authoritative timeline into its own view.
    ///
    /// `force` reloads a view that already has a timeline, which is how a view
    /// that fell behind the live event stream catches up. The load is keyed by
    /// session id rather than by a global generation, so a pane's fetch survives
    /// the user selecting another session while it is in flight and can never
    /// land in the wrong view.
    pub(in crate::app) fn load_session_group_view(
        &mut self,
        session_id: &VibexSessionId,
        force: bool,
        cx: &mut Context<Self>,
    ) {
        // This runs for every group member on every frame, so keep the lookups
        // borrowed and allocate an owned key only when a fetch is really queued.
        if !self.pinned_session_view_ids().contains(session_id.as_str())
            || (!force
                && self
                    .session_group_view_errors
                    .contains_key(session_id.as_str()))
            || self.session_group_view_loads.contains(session_id.as_str())
        {
            return;
        }
        let loaded = match self.view_session_id.as_ref() {
            Some(borrowed) if borrowed == session_id => {
                self.timeline.session_id.is_some()
                    && !self.agent_loading
                    && !self.timeline.needs_authoritative_refetch
            }
            _ => self
                .session_views
                .get(session_id.as_str())
                .is_some_and(|view| {
                    view.timeline.session_id.is_some()
                        && !view.agent_loading
                        && !view.timeline.needs_authoritative_refetch
                }),
        };
        if loaded && !force {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.session_group_view_loads
            .insert(session_id.as_str().to_string());
        self.session_group_view_errors.remove(session_id.as_str());
        let loading_id = session_id.clone();
        let authority = self.ui_state.sidebar.active_authority().to_string();
        let clipboard_bucket = self.clipboard_attachment_bucket();
        let runner = gpui_tokio::Tokio::spawn(cx, {
            let backend = backend.clone();
            let session_id = session_id.clone();
            async move {
                let mut items =
                    fetch_authoritative_timeline_via_backend(backend, session_id.clone()).await?;
                if let Some(bucket) = clipboard_bucket
                    && timeline_items_have_data_image_attachment(&items)
                {
                    items = tokio::task::spawn_blocking(move || {
                        materialize_timeline_items_images(&mut items, Some(&bucket));
                        items
                    })
                    .await
                    .map_err(|error| {
                        vibex_core::VibexError::storage(
                            "timeline_image_materialize_failed",
                            error.to_string(),
                        )
                    })?;
                }
                Ok::<_, vibex_core::VibexError>((session_id, items))
            }
        });
        cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    if this.ui_state.sidebar.active_authority() != authority {
                        return;
                    }
                    this.session_group_view_loads.remove(loading_id.as_str());
                    if !this.pinned_session_view_ids().contains(loading_id.as_str()) {
                        return;
                    }
                    match outcome {
                        Ok(Ok((session_id, items))) => {
                            this.adopt_session_view_timeline(session_id, items)
                        }
                        Ok(Err(error)) => {
                            this.session_group_view_errors
                                .insert(loading_id.as_str().to_string(), error.message);
                        }
                        Err(error) => {
                            this.session_group_view_errors
                                .insert(loading_id.as_str().to_string(), error.to_string());
                        }
                    }
                    cx.notify();
                });
            },
        )
        .detach();
    }

    /// Releases the views of sessions that just left a group.
    ///
    /// A session that is no longer grouped only needs its view while it is the
    /// selected one; everything else goes back to the ordinary bounded budget,
    /// and its load bookkeeping is cleared so rejoining can fetch again.
    pub(in crate::app) fn release_group_session_views(&mut self, session_ids: &[String]) {
        let grouped = self.ui_state.sidebar.organization.grouped_session_ids();
        let ad_hoc: BTreeSet<String> = self
            .ad_hoc_pane_layout
            .as_ref()
            .map(|layout| layout.tree.ordered_session_ids().into_iter().collect())
            .unwrap_or_default();
        for session_id in session_ids {
            if grouped.contains(session_id) || ad_hoc.contains(session_id) {
                continue;
            }
            self.session_group_view_loads.remove(session_id);
            if self.view_session_id.as_ref().map(VibexSessionId::as_str)
                == Some(session_id.as_str())
            {
                continue;
            }
            if self
                .selected_session_id
                .as_ref()
                .map(VibexSessionId::as_str)
                == Some(session_id.as_str())
            {
                continue;
            }
            self.forget_session_view(session_id);
        }
    }

    /// Points the group workspace at the session the sidebar just selected.
    ///
    /// A member row lives under its group, so selecting it has to move the
    /// workspace's focused pane and that pane's active tab as well. Without
    /// this the pane would keep rendering another session's live view under
    /// the wrong tab strip, because the pane renderer decides "focused" from
    /// the group layout and the conversation from the live view.
    pub(in crate::app) fn sync_session_group_focus(&mut self, session_id: &VibexSessionId) {
        // The ad-hoc split takes precedence exactly as it does in
        // `active_pane_host`, so the pane that lights up is the one painted.
        let host = if self.ad_hoc_pane_layout.as_ref().is_some_and(|layout| {
            layout
                .tree
                .pane_containing_session(session_id.as_str())
                .is_some()
        }) {
            PaneHostKey::AdHoc
        } else {
            let Some(group_id) = self
                .ui_state
                .sidebar
                .organization
                .group_of_session(session_id.as_str())
                .map(str::to_string)
            else {
                return;
            };
            PaneHostKey::Group(group_id)
        };
        let Some(layout) = self.pane_layout(&host) else {
            return;
        };
        let Some(pane_id) = layout.tree.pane_containing_session(session_id.as_str()) else {
            return;
        };
        let already_focused = layout.focused_pane_id == pane_id
            && layout
                .tree
                .find_pane(&pane_id)
                .and_then(|pane| pane.active_session_id.as_deref())
                == Some(session_id.as_str());
        if already_focused {
            return;
        }
        let Some(layout) = self.pane_layout_mut(&host) else {
            return;
        };
        layout.focused_pane_id = pane_id.clone();
        layout.tree.focus_session(&pane_id, session_id.as_str());
        // A maximized workspace only paints its maximized pane, so the
        // maximization follows the selection or the chosen session would stay
        // invisible.
        if layout.maximized_pane_id.is_some() {
            layout.maximized_pane_id = Some(pane_id);
        }
        self.save_pane_focus_change(&host);
    }

    /// Saves a focus change on a host's layout. A group's is saved with the
    /// window state. The ad-hoc split's is not: a restored split takes its
    /// focus from the selected session (`restore_ad_hoc_pane_layout`), so a
    /// click between its panes stays disk-free. Neither is a layout edit, so
    /// nothing is synced or published.
    pub(in crate::app) fn save_pane_focus_change(&mut self, host: &PaneHostKey) {
        if host.group_id().is_some() {
            self.queue_ui_state();
        }
    }

    /// Asks the pane that just took the keyboard to hand it to its content.
    ///
    /// A terminal pane takes the keyboard into its own grid; a conversation
    /// pane puts the caret back into its composer. Both surfaces are built by
    /// that pane's next render, so the request is remembered rather than acted
    /// on here, and each surface consumes the request that names it.
    pub(in crate::app) fn request_session_group_pane_keyboard(&mut self, session_id: &str) {
        if self
            .registered_session(session_id)
            .is_some_and(AgentSession::is_terminal)
        {
            self.session_terminal_focus_request = Some(session_id.to_string());
        } else {
            self.session_group_composer_focus_request = Some(session_id.to_string());
        }
    }

    pub(in crate::app) fn focus_session_group_pane(
        &mut self,
        host: &PaneHostKey,
        pane_id: &str,
        cx: &mut Context<Self>,
    ) {
        let active = self
            .pane_layout(host)
            .and_then(|layout| layout.tree.find_pane(pane_id))
            .and_then(|pane| pane.active_session_id.clone());
        let changed = self
            .pane_layout_mut(host)
            .is_some_and(|layout| layout.focus_pane(pane_id));
        if changed {
            self.save_pane_focus_change(host);
        }
        if changed && let Some(session_id) = active.as_deref() {
            self.request_session_group_pane_keyboard(session_id);
        }
        if let Some(session_id) = active
            && let Ok(session_id) = VibexSessionId::parse(&session_id)
            && self.selected_session_id.as_ref() != Some(&session_id)
        {
            self.select_session(session_id, cx);
            // The find bar follows the focused pane, so the match it was on
            // belonged to the pane that just lost the keyboard. Re-anchor on the
            // conversation it now searches instead of leaving an index that
            // points into the other pane's timeline.
            if self.conversation_find_open {
                self.conversation_find_active_index = 0;
                self.reveal_active_conversation_find_match(cx);
            }
            return;
        }
        if changed {
            cx.notify();
        }
    }

    pub(in crate::app) fn focus_session_group_tab(
        &mut self,
        host: &PaneHostKey,
        pane_id: &str,
        session_id: &str,
        cx: &mut Context<Self>,
    ) {
        let changed = self.pane_layout_mut(host).is_some_and(|layout| {
            layout.focus_pane(pane_id) | layout.tree.focus_session(pane_id, session_id)
        });
        if changed {
            self.save_pane_focus_change(host);
        }
        if changed {
            self.request_session_group_pane_keyboard(session_id);
        }
        if let Ok(session_id) = VibexSessionId::parse(session_id)
            && self.selected_session_id.as_ref() != Some(&session_id)
        {
            self.select_session(session_id, cx);
            return;
        }
        if changed {
            cx.notify();
        }
    }

    /// Lands a dragged session tab next to the tab it was dropped on.
    ///
    /// The target pane is the strip the tab was dropped into, so this covers
    /// both halves of one gesture: a reorder inside a pane, and a move into
    /// another pane's strip that also picks the landing slot.
    pub(in crate::app) fn reorder_session_group_tab(
        &mut self,
        host: &PaneHostKey,
        pane_id: &str,
        session_id: &str,
        anchor_session_id: &str,
        after: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let selected_session = self
            .selected_session_id
            .as_ref()
            .map(|id| id.as_str().to_string());
        let changed = self.pane_layout_mut(host).is_some_and(|layout| {
            let moved = layout.tree.move_session_to_pane(session_id, pane_id)
                | layout
                    .tree
                    .reorder_pane_session(pane_id, session_id, anchor_session_id, after)
                | layout.tree.focus_session(pane_id, session_id);
            let focus_target = selected_session
                .as_deref()
                .and_then(|selected| layout.tree.pane_containing_session(selected))
                .unwrap_or_else(|| pane_id.to_string());
            moved | layout.focus_pane(&focus_target)
        });
        self.session_group_tab_drop_target = None;
        self.session_group_pane_drop_target = None;
        if changed {
            self.commit_pane_layout_change(host);
            if matches!(host, PaneHostKey::AdHoc) {
                self.sync_selected_session_workspace_scope(cx);
            }
        }
        cx.notify();
        changed
    }

    /// Records which edge of which pane a drag is hovering, so the drop overlay
    /// can show where the session will land.
    ///
    /// `dragged_session_id` is the tab being dragged, when the drag started in a
    /// pane. A drag that has not left the pane it came from cannot reorder
    /// anything below the strip — a tab lands next to a sibling tab, which the
    /// tab's own drop handler resolves — so anywhere below the tab strip is a
    /// request to split that pane, on the axis the pointer moved along. Without
    /// this the middle of the pane resolved to "move into this pane", which is a
    /// no-op for the source pane, and the only way to split was to drag the tab
    /// onto a different pane.
    ///
    /// Only the pane the pointer is inside may claim the target; the region and
    /// that ownership check both live in [`session_group_pane_drop_region`].
    pub(in crate::app) fn track_session_group_pane_drop(
        &mut self,
        host: &PaneHostKey,
        pane_id: &str,
        dragged_session_id: Option<&str>,
        bounds: gpui::Bounds<gpui::Pixels>,
        position: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        let same_pane = dragged_session_id.is_some_and(|session_id| {
            self.session_group_session_pane(host, session_id).as_deref() == Some(pane_id)
        });
        let Some(region) = session_group_pane_drop_region(bounds, position, same_pane) else {
            // The pointer is not over this pane. Every pane hears every move, so
            // this one releases the target only while it still owns it: the pane
            // the pointer moved into may have claimed it already, and clearing
            // here would throw that claim away.
            if self
                .session_group_pane_drop_target
                .as_ref()
                .is_some_and(|target| target.pane_id == pane_id)
            {
                self.session_group_pane_drop_target = None;
                cx.notify();
            }
            return;
        };
        // A tab target is only meaningful while the pointer is on the strip; a
        // move into the conversation below has to drop it, or the next drop
        // would still reorder against a tab the pointer already left.
        if region != SessionGroupPaneDropRegion::TabGroup
            && self
                .session_group_tab_drop_target
                .as_ref()
                .is_some_and(|target| target.pane_id == pane_id)
        {
            self.session_group_tab_drop_target = None;
        }
        let cleared_sidebar = self.clear_sidebar_drag_targets();
        let next = SessionGroupPaneDropTarget {
            pane_id: pane_id.to_string(),
            region,
        };
        if self.session_group_pane_drop_target.as_ref() != Some(&next) || cleared_sidebar {
            self.session_group_pane_drop_target = Some(next);
            cx.notify();
        }
    }

    /// Drops a sidebar session on a pane: in a group the session joins the
    /// group, in an ad-hoc split it is only placed in the layout, and then it
    /// follows the same path as a tab dragged inside the workspace.
    pub(in crate::app) fn drop_sidebar_session_on_group_pane(
        &mut self,
        host: &PaneHostKey,
        pane_id: &str,
        session_id: &str,
        dragged_session_ids: &[String],
        region: SessionGroupPaneDropRegion,
        cx: &mut Context<Self>,
    ) -> SidebarPaneDropOutcome {
        self.clear_sidebar_drag_targets();
        self.sidebar_session_drag_state = None;
        // Joining is a group's gesture. An ad-hoc split has no membership: the
        // session is placed in the pane it was dropped on — and nothing else
        // about it changes, so sessions of any project can sit side by side.
        let Some(group_id) = host.group_id() else {
            return self.place_session_in_ad_hoc_pane(pane_id, session_id, region, cx);
        };
        let already_member = self
            .ui_state
            .sidebar
            .organization
            .group(group_id)
            .is_some_and(|group| group.contains(session_id));
        if !already_member {
            let mut joining = self.dragged_group_session_ids(dragged_session_ids);
            if !joining.iter().any(|id| id == session_id) {
                joining.push(session_id.to_string());
            }
            let session_workspaces = self.sidebar_session_workspaces();
            if !self.ui_state.sidebar.organization.add_sessions_to_group(
                group_id,
                &joining,
                &session_workspaces,
            ) {
                return SidebarPaneDropOutcome::Ignored;
            }
            self.ui_state
                .sidebar
                .organization
                .collapsed_group_ids
                .remove(group_id);
        }
        self.drop_session_group_tab(host, pane_id, session_id, region, cx);
        SidebarPaneDropOutcome::Applied
    }

    /// Places a session dropped from the sidebar in one pane of the ad-hoc
    /// split: a split region opens it in a new pane beside `pane_id`, anywhere
    /// else makes it that pane's active tab.
    ///
    /// The split is atomic, so a layout at `SESSION_GROUP_PANE_LIMIT` refuses
    /// the drop instead of leaving the session behind as a stray tab.
    pub(in crate::app) fn place_session_in_ad_hoc_pane(
        &mut self,
        pane_id: &str,
        session_id: &str,
        region: SessionGroupPaneDropRegion,
        cx: &mut Context<Self>,
    ) -> SidebarPaneDropOutcome {
        self.clear_sidebar_drag_targets();
        self.sidebar_session_drag_state = None;
        if !self.session_can_join_ad_hoc_split(session_id) {
            self.session_group_pane_drop_target = None;
            cx.notify();
            return SidebarPaneDropOutcome::Ignored;
        }
        let is_split_region = matches!(
            region,
            SessionGroupPaneDropRegion::Right | SessionGroupPaneDropRegion::Bottom
        );
        if is_split_region
            && self.ad_hoc_pane_layout.as_ref().is_some_and(|layout| {
                layout.tree.pane_count() >= vibex_desktop_model::SESSION_GROUP_PANE_LIMIT
            })
        {
            self.session_group_pane_drop_target = None;
            cx.notify();
            return SidebarPaneDropOutcome::PaneLimitReached;
        }
        let changed = self.ad_hoc_pane_layout.as_mut().is_some_and(|layout| {
            let direction = match region {
                SessionGroupPaneDropRegion::Right => {
                    Some(vibex_desktop_model::SplitDirection::Horizontal)
                }
                SessionGroupPaneDropRegion::Bottom => {
                    Some(vibex_desktop_model::SplitDirection::Vertical)
                }
                SessionGroupPaneDropRegion::TabGroup | SessionGroupPaneDropRegion::Content => None,
            };
            match direction {
                Some(direction) => layout
                    .split_with_new_session(
                        pane_id,
                        session_id,
                        direction,
                        RequestId::new().to_string(),
                        RequestId::new().to_string(),
                    )
                    .is_some(),
                None => layout.add_session_to_pane(pane_id, session_id),
            }
        });
        self.session_group_pane_drop_target = None;
        if changed {
            self.commit_pane_layout_change(&PaneHostKey::AdHoc);
            if let Ok(session_id) = VibexSessionId::parse(session_id)
                && self.selected_session_id.as_ref() != Some(&session_id)
            {
                self.select_session(session_id, cx);
            }
            cx.notify();
            SidebarPaneDropOutcome::Applied
        } else {
            cx.notify();
            SidebarPaneDropOutcome::Ignored
        }
    }

    /// Refuses a tab drag that a pane of `host` must not take, clearing the
    /// drag's hover state. Answers `true` when the drop is refused.
    ///
    /// Where a `SessionGroupTabDrag` may land:
    ///
    /// - A pane, or a tab in a pane's strip, takes only a drag from its own
    ///   host. One host is on screen at a time, so a drag from another host
    ///   means the active host switched mid-drag — the keyboard moved to a
    ///   session outside it, or the group or split went away. The session is
    ///   not in this layout and every host's first pane has the same id, so
    ///   applying the drop would edit the wrong layout: a drop on a pane edge
    ///   would open a stray empty pane there.
    /// - The sidebar acts on the drag's own host, whichever host is in front:
    ///   it takes the session out of the group or split it was dragged from.
    /// - The plain session view has no host. A tab dropped there opens its
    ///   session beside the one on screen — the path a sidebar row's drop of
    ///   the same session takes, so a group keeps the session — and is not
    ///   a move between hosts, so it is not refused.
    pub(in crate::app) fn refuse_cross_host_tab_drop(
        &mut self,
        drag: &SessionGroupTabDrag,
        host: &PaneHostKey,
        cx: &mut Context<Self>,
    ) -> bool {
        if drag.host == *host {
            return false;
        }
        self.session_group_pane_drop_target = None;
        self.session_group_tab_drop_target = None;
        self.session_group_tab_removal_active = false;
        cx.notify();
        true
    }

    /// Lands a tab dropped on a pane (below its tab strip, or on the strip
    /// past its tabs) where the overlay said it would: a split on the right or
    /// bottom edge, or a tab of the pane anywhere else.
    pub(in crate::app) fn drop_session_group_tab_drag_on_pane(
        &mut self,
        drag: &SessionGroupTabDrag,
        host: &PaneHostKey,
        pane_id: &str,
        cx: &mut Context<Self>,
    ) {
        if self.refuse_cross_host_tab_drop(drag, host, cx) {
            return;
        }
        let target = self.session_group_pane_drop_target.take();
        self.session_group_tab_drop_target = None;
        self.session_group_tab_removal_active = false;
        let region = target
            .filter(|target| target.pane_id == pane_id)
            .map(|target| target.region)
            .unwrap_or(SessionGroupPaneDropRegion::TabGroup);
        self.drop_session_group_tab(host, pane_id, &drag.session_id, region, cx);
    }

    pub(in crate::app) fn drop_session_group_tab(
        &mut self,
        host: &PaneHostKey,
        pane_id: &str,
        session_id: &str,
        region: SessionGroupPaneDropRegion,
        cx: &mut Context<Self>,
    ) {
        let new_pane_id = RequestId::new().to_string();
        let new_split_id = RequestId::new().to_string();
        let direction = if region == SessionGroupPaneDropRegion::Right {
            vibex_desktop_model::SplitDirection::Horizontal
        } else {
            vibex_desktop_model::SplitDirection::Vertical
        };
        let selected_session = self
            .selected_session_id
            .as_ref()
            .map(|id| id.as_str().to_string());
        let changed = match region {
            SessionGroupPaneDropRegion::TabGroup | SessionGroupPaneDropRegion::Content => {
                self.pane_layout_mut(host).is_some_and(|layout| {
                    let moved = layout.tree.move_session_to_pane(session_id, pane_id)
                        | layout.tree.focus_session(pane_id, session_id);
                    if moved {
                        let focus_target = selected_session
                            .as_deref()
                            .and_then(|selected| layout.tree.pane_containing_session(selected))
                            .unwrap_or_else(|| pane_id.to_string());
                        layout.focus_pane(&focus_target);
                    }
                    moved
                })
            }
            SessionGroupPaneDropRegion::Right | SessionGroupPaneDropRegion::Bottom => {
                self.pane_layout_mut(host).is_some_and(|layout| {
                    // A session that can move out of its pane becomes a real
                    // split. A pane whose only tab is the dragged one has
                    // nothing to leave behind, so the split opens an empty
                    // pane that the next drag fills.
                    let target_pane = layout
                        .tree
                        .split_with_session(
                            pane_id,
                            session_id,
                            direction,
                            new_pane_id.clone(),
                            new_split_id.clone(),
                            SessionGroupSplitPosition::After,
                        )
                        .or_else(|| {
                            layout
                                .tree
                                .split_open_pane(
                                    pane_id,
                                    direction,
                                    new_pane_id.clone(),
                                    new_split_id.clone(),
                                    SessionGroupSplitPosition::After,
                                )
                                .map(|_| pane_id.to_string())
                        });
                    if let Some(target_pane) = target_pane {
                        let focus_target = selected_session
                            .as_deref()
                            .and_then(|selected| layout.tree.pane_containing_session(selected))
                            .unwrap_or(target_pane);
                        layout.focus_pane(&focus_target);
                        true
                    } else {
                        false
                    }
                })
            }
        };
        self.session_group_pane_drop_target = None;
        if changed {
            self.commit_pane_layout_change(host);
            if matches!(host, PaneHostKey::AdHoc) {
                self.sync_selected_session_workspace_scope(cx);
            }
        }
        cx.notify();
    }

    /// Collapses a host's split back to one pane.
    ///
    /// A group's merged pane holds every member, including members no pane
    /// was showing. An ad-hoc split has nothing to keep once it is one pane:
    /// merging it returns the plain view of the session the reader is on.
    pub(in crate::app) fn merge_session_group_panes(
        &mut self,
        host: &PaneHostKey,
        cx: &mut Context<Self>,
    ) {
        let changed = match host {
            PaneHostKey::Group(group_id) => self
                .ui_state
                .sidebar
                .organization
                .group_mut(group_id)
                .is_some_and(|group| group.merge_panes()),
            PaneHostKey::AdHoc => {
                let open = self.ad_hoc_pane_layout.is_some();
                self.dissolve_ad_hoc_pane_layout();
                open
            }
        };
        if changed {
            self.commit_pane_layout_change(host);
            if matches!(host, PaneHostKey::AdHoc) {
                self.sync_selected_session_workspace_scope(cx);
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn render_sidebar_group(
        &mut self,
        rt: &Rc<SidebarRuntimeRenderContext>,
        group_id: String,
        sessions: &[AgentSession],
        children: Vec<AnyElement>,
        reorder_enabled: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(group) = rt.org_view.organization.group(&group_id).cloned() else {
            return Empty.into_any_element();
        };
        let is_focal = rt.is_focal;
        let editable = rt.editable;
        let runtime_id = rt.runtime_id.clone();
        let collapsed = rt.org_view.organization.group_is_collapsed(&group_id);
        let renaming = self.sidebar_rename_runtime_matches(&runtime_id)
            && self.sidebar_rename_target == Some(SidebarRenameTarget::Group(group_id.clone()));
        let group_name = group.name.clone();
        let member_count = group.member_count();
        // While this row's context menu is open the row keeps the hover wash,
        // the way a session row does, so the reader can see which group the
        // menu's commands act on while the pointer sits on the menu.
        let context_menu_hovered = self.sidebar_context_menu_runtime_matches(&runtime_id)
            && self.sidebar_context_menu_target
                == Some(SidebarContextMenuTarget::Group(group_id.clone()));
        // A collapsed group stands in for its members, so it reports their
        // status; an expanded one lets each member row speak for itself.
        let collapsed_status = collapsed
            .then(|| {
                if is_focal {
                    self.session_group_status(&group)
                } else {
                    self.session_group_status_for_runtime(rt, &group, sessions)
                }
            })
            .flatten();
        let pinned = group.pinned;
        // A group that never made its own choice follows its project, which is
        // what makes the shell-wide default reach a group the reader did not
        // touch.
        let auto_continue = group
            .auto_continue
            .unwrap_or_else(|| rt.project_auto_continue_enabled(&group.project_id));
        let avatars = if is_focal {
            self.session_group_avatars(&group, cx)
        } else {
            self.session_group_avatars_for_runtime(&group, sessions, cx)
        };
        let hover_group = rt.scoped_id("sidebar-group", &group_id);
        let click_group_id = group_id.clone();
        let click_rt_id = runtime_id.clone();
        let item = SidebarOrganizationItem::Group(group_id.clone());
        let drop_position =
            self.sidebar_organization_drop_position_for_runtime(&runtime_id, &item, cx);
        let active_session_drag = self
            .sidebar_session_drag_state
            .as_ref()
            .filter(|state| cx.has_active_drag() && state.runtime_id == runtime_id)
            .map(|state| state.session_ids.clone());
        let drop_active = active_session_drag.is_some()
            && drop_position == Some(SidebarOrganizationDropPosition::Into);
        let active_group_drag = self.sidebar_group_drag_state.as_ref().is_some_and(|state| {
            cx.has_active_drag() && state.runtime_id == runtime_id && state.group_id == group_id
        });
        let rename_error = renaming
            .then(|| self.sidebar_rename_error.clone())
            .flatten();

        let context_entity = cx.weak_entity();
        let menu_rt_id = runtime_id.clone();
        let menu_group_id = group_id.clone();
        let menu_group_name = group_name.clone();
        let release_group_id = group_id.clone();
        let release_out_group_id = group_id.clone();
        let session_drop_group_id = group_id.clone();
        let session_drop_rt_id = runtime_id.clone();
        let group_drag_target_group_id = group_id.clone();
        let group_drag_target_rt_id = runtime_id.clone();
        let toggle_group_id = group_id.clone();
        let toggle_rt_id = runtime_id.clone();
        let menu_button_rt_id = runtime_id.clone();
        let menu_button_group_id = group_id.clone();
        let menu_button_group_name = group_name.clone();
        let menu_button_entity = cx.weak_entity();
        let new_session_group_id = group_id.clone();
        let new_session_project_id = ProjectId::parse(group.project_id.as_str()).ok();
        let new_session_rt_id = runtime_id.clone();
        let group_toggle_label = if collapsed {
            locale::text("Expand group", "展开会话组", "展開會話組")
        } else {
            locale::text("Collapse group", "折叠会话组", "摺疊會話組")
        };
        let group_actions_label =
            sidebar_session_group_actions_label(self.resolved_locale(), &group_name);
        let group_new_session_label =
            sidebar_new_session_for_group_label(self.resolved_locale(), &group_name);
        let drag_payload = SidebarGroupDrag {
            source_runtime_id: runtime_id.clone(),
            group_id: group_id.clone(),
            label: group_name.clone().into(),
            member_count,
        };
        let drag_entity = cx.weak_entity();
        let group_hover_key = motion::hover_key("sidebar-group", rt.scoped_hover_target(&group_id));
        let row_rest_background = if drop_active {
            cx.theme().tokens.drop_target.into()
        } else if context_menu_hovered {
            theme::hover_wash(cx.theme().is_dark())
        } else {
            cx.theme().transparent
        };
        let row_owns_fill = drop_active || context_menu_hovered || renaming;

        let mut row = div()
            .id(rt.scoped_id("sidebar-group-row", &group_id))
            .debug_selector({
                let selector = rt.debug_selector("sidebar-group-row", &group_id);
                move || selector.clone()
            })
            .group(hover_group.clone())
            .relative()
            .h(px(SIDEBAR_REORDER_ROW_HEIGHT))
            .min_h(px(SIDEBAR_REORDER_ROW_HEIGHT))
            .w_full()
            .min_w_0()
            .cursor_pointer()
            .rounded(px(8.0))
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .when(renaming, |this| {
                this.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            })
            .aria_expanded(!collapsed)
            .aria_label(group_name.clone())
            .bg(row_rest_background)
            .on_hover(motion::hover_track_row_listener(
                cx.entity_id(),
                SIDEBAR_SESSION_LIST_HOVER_TRACK,
                group_hover_key.clone(),
                row_owns_fill,
            ))
            .on_prepaint(motion::hover_track_row_prepaint(
                SIDEBAR_SESSION_LIST_HOVER_TRACK,
                group_hover_key,
                8.0,
                row_owns_fill,
            ))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.clear_sidebar_context_menu_target(cx);
                if renaming {
                    return;
                }
                let modifiers = event.modifiers();
                if editable
                    && !this.sidebar_row_shows_batch_checkbox(&click_rt_id, editable)
                    && event.click_count() >= 2
                    && !modifiers.shift
                    && !modifiers.control
                    && !modifiers.platform
                {
                    // Restore the expansion state toggled by the first click of the pair.
                    if is_focal {
                        this.toggle_sidebar_group(&click_group_id, cx);
                        this.begin_sidebar_group_rename(click_group_id.clone(), window, cx);
                    } else {
                        this.toggle_sidebar_group_for_runtime(&click_rt_id, &click_group_id, cx);
                        this.begin_sidebar_group_rename_for_runtime(
                            click_rt_id.clone(),
                            click_group_id.clone(),
                            window,
                            cx,
                        );
                    }
                    return;
                }
                if is_focal {
                    this.toggle_sidebar_group(&click_group_id, cx);
                } else {
                    this.toggle_sidebar_group_for_runtime(&click_rt_id, &click_group_id, cx);
                }
            }))
            .when_some(drop_position, |this, position| {
                this.when(position != SidebarOrganizationDropPosition::Into, |this| {
                    this.child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .h(px(2.0))
                            .bg(cx.theme().drag_border)
                            .map(|line| {
                                if position == SidebarOrganizationDropPosition::After {
                                    line.bottom_0()
                                } else {
                                    line.top_0()
                                }
                            }),
                    )
                })
            })
            .when(reorder_enabled && editable && !renaming, |this| {
                this.on_mouse_up(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.finish_sidebar_group_drag(&release_group_id, cx)
                    }),
                )
                .on_mouse_up_out(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.finish_sidebar_group_drag(&release_out_group_id, cx)
                    }),
                )
                .on_drag(drag_payload, move |drag, _, _, cx| {
                    cx.stop_propagation();
                    let _ = drag_entity.update(cx, |this, cx| {
                        this.start_sidebar_group_drag(drag, cx);
                    });
                    cx.new(|_| drag.clone())
                })
                // Another group is a sibling, so a group dropped on this row
                // lands before or after it, inside this group's own parent.
                .on_drag_move(cx.listener(
                    move |this, event: &DragMoveEvent<SidebarGroupDrag>, _, cx| {
                        if !event.bounds.contains(&event.event.position) {
                            return;
                        }
                        let drag = event.drag(cx);
                        if drag.source_runtime_id != group_drag_target_rt_id {
                            return;
                        }
                        let drag_group_id = drag.group_id.clone();
                        if drag_group_id == group_drag_target_group_id {
                            return;
                        }
                        cx.stop_propagation();
                        this.set_sidebar_organization_drop_target_for_runtime(
                            group_drag_target_rt_id.clone(),
                            vec![SidebarOrganizationItem::Group(drag_group_id)],
                            SidebarOrganizationItem::Group(group_drag_target_group_id.clone()),
                            if event.event.position.y >= event.bounds.center().y {
                                SidebarOrganizationDropPosition::After
                            } else {
                                SidebarOrganizationDropPosition::Before
                            },
                            cx,
                        );
                    },
                ))
            })
            .on_drop(
                cx.listener(move |this, drag: &SidebarSessionDrag, window, cx| {
                    if drag.source_runtime_id != session_drop_rt_id {
                        return;
                    }
                    if is_focal {
                        this.finish_sidebar_session_drag_into_group(
                            &drag.workspace_id,
                            &drag.session_ids,
                            &session_drop_group_id,
                            window,
                            cx,
                        );
                    } else {
                        this.finish_sidebar_session_drag_into_group_for_runtime(
                            &drag.source_runtime_id,
                            &session_drop_rt_id,
                            &drag.workspace_id,
                            &drag.session_ids,
                            &session_drop_group_id,
                            window,
                            cx,
                        );
                    }
                    cx.stop_propagation();
                }),
            )
            .on_drop(cx.listener(|this, drag: &SidebarGroupDrag, _, cx| {
                this.finish_sidebar_group_drag(&drag.group_id, cx);
                cx.stop_propagation();
            }))
            .when(active_group_drag, |this| this.opacity(0.45))
            .when(renaming, |this| {
                this.on_key_down(cx.listener(Self::on_sidebar_rename_key_down))
            })
            .child(
                h_flex()
                    // The menu hangs off the row's content, not off the row
                    // itself, exactly as a session row's does. A trigger
                    // registered on the same element as the row's right-click
                    // guard never fires: the guard consumes the press first.
                    .id(rt.scoped_id("sidebar-group-select", &group_id))
                    .context_menu(move |menu, window, cx| {
                        Self::build_sidebar_group_menu(
                            menu,
                            menu_rt_id.clone(),
                            is_focal,
                            editable,
                            pinned,
                            menu_group_id.clone(),
                            menu_group_name.clone(),
                            auto_continue,
                            context_entity.clone(),
                            window,
                            cx,
                        )
                    })
                    .size_full()
                    .min_w_0()
                    .items_center()
                    .gap_2()
                    // The row starts on the same column a session row starts
                    // its content on, so the chevron below lines up with that
                    // row's Agent logo and a group reads as a sibling of the
                    // sessions it holds.
                    .pl(px(SIDEBAR_WORKSPACE_SESSION_CARD_OVERHANG))
                    .pr_2()
                    .child(
                        // The disclosure chevron is the row's first laid-out
                        // content, so it lands on the exact column a sibling
                        // session row puts its Agent logo in. The avatars follow
                        // it instead of sharing that column.
                        sidebar_icon(if collapsed {
                            "icons/vibex/chevrons-right.svg"
                        } else {
                            "icons/vibex/chevrons-down-up.svg"
                        })
                        .flex_none()
                        .size(px(SIDEBAR_GROUP_CHEVRON_SIZE))
                        .text_color(cx.theme().sidebar_foreground.opacity(0.60)),
                    )
                    .child(div().flex_none().child(avatars))
                    .when(!renaming, |this| {
                        this.child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .text_sm()
                                .font_medium()
                                .text_color(cx.theme().sidebar_foreground)
                                .child(group_name.clone()),
                        )
                    })
                    .when(renaming, |this| {
                        this.child(
                            Input::new(&self.sidebar_rename_input)
                                .small()
                                .h(px(24.0))
                                .flex_1()
                                .min_w_0(),
                        )
                    })
                    .child(
                        // The trailing column is the same one a session row
                        // keeps for its status, so the count and a member's
                        // status land on one vertical line across both rows.
                        h_flex()
                            .w(px(SIDEBAR_STATUS_COLUMN_WIDTH))
                            .flex_none()
                            .items_center()
                            .justify_end()
                            .gap(px(6.0))
                            .text_sm()
                            .text_color(cx.theme().sidebar_foreground.opacity(0.48))
                            .when_some(collapsed_status, |this, status| {
                                this.child(sidebar_aggregate_status_indicator(
                                    status,
                                    auto_continue,
                                    cx,
                                ))
                            })
                            .when(
                                collapsed_status.is_none() && !renaming && reorder_enabled,
                                |this| {
                                    this.child(
                                        // The row no longer reports its member
                                        // count: the avatars already say who is
                                        // inside. The slot instead carries the
                                        // hover action cluster, shaped like the
                                        // project row's — collapse, more, new
                                        // session — so a group offers the same
                                        // three answers on hover.
                                        h_flex()
                                            .id(rt.scoped_raw_id(format!(
                                                "sidebar-group-actions-{group_id}"
                                            )))
                                            .flex_none()
                                            .h(px(24.0))
                                            .items_center()
                                            .gap(px(2.0))
                                            .invisible()
                                            .group_hover(&hover_group, |style| style.visible())
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .on_click(|_, _, cx| cx.stop_propagation())
                                            .child(
                                                Button::new(rt.scoped_raw_id(format!(
                                                    "sidebar-group-toggle-{group_id}"
                                                )))
                                                .xsmall()
                                                .with_variant(sidebar_ghost_variant(cx))
                                                .compact()
                                                .w(px(24.0))
                                                .h(px(24.0))
                                                .icon(if collapsed {
                                                    IconName::ChevronRight
                                                } else {
                                                    IconName::ChevronDown
                                                })
                                                .tooltip(group_toggle_label)
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    if is_focal {
                                                        this.toggle_sidebar_group(
                                                            &toggle_group_id,
                                                            cx,
                                                        );
                                                    } else {
                                                        this.toggle_sidebar_group_for_runtime(
                                                            &toggle_rt_id,
                                                            &toggle_group_id,
                                                            cx,
                                                        );
                                                    }
                                                })),
                                            )
                                            .child({
                                                let menu_hover_key = rt.scoped_raw_id(format!(
                                                    "sidebar-row-icon:group-menu-{group_id}"
                                                ));
                                                crate::animated_icon::hover_icon_wrapper(
                                                    menu_hover_key.clone(),
                                                    cx.entity_id(),
                                                    Button::new(rt.scoped_raw_id(format!(
                                                        "sidebar-group-menu-{group_id}"
                                                    )))
                                                    .xsmall()
                                                    .with_variant(sidebar_ghost_variant(cx))
                                                    .compact()
                                                    .w(px(24.0))
                                                    .h(px(24.0))
                                                    .p(px(0.0))
                                                    .child(
                                                        crate::animated_icon::AnimatedIcon::for_hover_key(
                                                            crate::animated_icon::AnimatedIconKind::Ellipsis,
                                                            menu_hover_key.as_ref(),
                                                        )
                                                        .size(px(12.0)),
                                                    )
                                                    .tooltip(group_actions_label)
                                                    .dropdown_menu(move |menu, window, cx| {
                                                        Self::build_sidebar_group_menu(
                                                            menu,
                                                            menu_button_rt_id.clone(),
                                                            is_focal,
                                                            editable,
                                                            pinned,
                                                            menu_button_group_id.clone(),
                                                            menu_button_group_name.clone(),
                                                            auto_continue,
                                                            menu_button_entity.clone(),
                                                            window,
                                                            cx,
                                                        )
                                                    })
                                                    .anchor(gpui::Anchor::TopRight),
                                                )
                                            })
                                            .child({
                                                let new_hover_key = rt.scoped_raw_id(format!(
                                                    "sidebar-row-icon:group-new-{group_id}"
                                                ));
                                                crate::animated_icon::hover_icon_wrapper(
                                                    new_hover_key.clone(),
                                                    cx.entity_id(),
                                                    Button::new(rt.scoped_raw_id(format!(
                                                        "sidebar-group-new-{group_id}"
                                                    )))
                                                    .xsmall()
                                                    .with_variant(sidebar_ghost_variant(cx))
                                                    .compact()
                                                    .w(px(24.0))
                                                    .h(px(24.0))
                                                    .p(px(0.0))
                                                    .child(
                                                        crate::animated_icon::AnimatedIcon::for_hover_key(
                                                            crate::animated_icon::AnimatedIconKind::Plus,
                                                            new_hover_key.as_ref(),
                                                        )
                                                        .size(px(12.0)),
                                                    )
                                                    .accessibility_label(
                                                        group_new_session_label.clone(),
                                                    )
                                                    .tooltip(group_new_session_label)
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            cx.stop_propagation();
                                                            if is_focal {
                                                                this.open_new_session_in_group(
                                                                    new_session_group_id.clone(),
                                                                    window,
                                                                    cx,
                                                                );
                                                            } else if let Some(project_id) =
                                                                new_session_project_id.clone()
                                                            {
                                                                this.open_new_session_on_runtime_group(
                                                                    new_session_rt_id.clone(),
                                                                    project_id,
                                                                    new_session_group_id.clone(),
                                                                    window,
                                                                    cx,
                                                                );
                                                            }
                                                        },
                                                    )),
                                                )
                                            }),
                                    )
                                },
                            )
                            .when(pinned, |this| {
                                this.child(
                                    sidebar_icon("icons/vibex/pin.svg")
                                        .size(px(12.0))
                                        .text_color(cx.theme().warning),
                                )
                            }),
                    ),
            );
        if renaming {
            row = row.child(
                div()
                    .absolute()
                    .left(px(SIDEBAR_WORKSPACE_SESSION_CARD_OVERHANG))
                    .right_2()
                    .top(px(26.0))
                    .when_some(rename_error, |this, error| {
                        this.child(div().text_xs().text_color(cx.theme().danger).child(error))
                    }),
            );
        }
        let mut container = v_flex().w_full().min_w_0().child(row);
        if !collapsed {
            // Member rows sit one level in from the group header, the same step
            // a folder uses. The indent is what tells a grouped session apart
            // from a loose one and shows where the group's membership starts and
            // ends.
            container = container.child(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap(px(SIDEBAR_SESSION_CONTENT_GAP))
                    .pl(px(SIDEBAR_FOLDER_CHILD_INDENT))
                    .children(children),
            );
        }
        container.into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn build_sidebar_group_menu(
        mut menu: PopupMenu,
        runtime_id: String,
        is_focal: bool,
        editable: bool,
        pinned: bool,
        group_id: String,
        group_name: String,
        auto_continue: bool,
        entity: gpui::WeakEntity<Self>,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let popup_entity = cx.entity();
        let _ = entity.update(cx, |this, cx| this.begin_sidebar_menu_hover(cx));
        Self::hold_sidebar_hover_preview_for_menu(&popup_entity, &entity, window, cx);
        Self::bind_sidebar_context_menu_target_for_runtime(
            &popup_entity,
            runtime_id.clone(),
            SidebarContextMenuTarget::Group(group_id.clone()),
            &entity,
            window,
            cx,
        );
        let auto_continue_entity = entity.clone();
        let auto_continue_id = group_id.clone();
        let auto_continue_rt = runtime_id.clone();
        let pin_entity = entity.clone();
        let pin_id = group_id.clone();
        let pin_rt = runtime_id.clone();
        let pin_label = if pinned {
            locale::text("Unpin", "取消置顶", "取消置頂")
        } else {
            locale::text("Pin", "置顶", "置頂")
        };
        let rename_entity = entity.clone();
        let rename_id = group_id.clone();
        let rename_rt = runtime_id.clone();
        let clone_entity = entity.clone();
        let clone_group_id = group_id.clone();
        let has_clone_targets = is_focal
            && entity
                .upgrade()
                .map(|this| this.read_with(cx, |this, _| this.has_clone_target_instances()))
                .unwrap_or(false);
        let dissolve_entity = entity.clone();
        let dissolve_id = group_id.clone();
        let dissolve_rt = runtime_id.clone();
        let archive_entity = entity.clone();
        let archive_id = group_id.clone();
        let archive_rt = runtime_id.clone();
        let delete_entity = entity.clone();
        let delete_id = group_id.clone();
        let delete_rt = runtime_id;
        menu = menu
            // The group's own name titles the menu, the way a folder's name
            // titles its menu, instead of trailing every action.
            .item(PopupMenuItem::label(group_name))
            .separator()
            .item(
                PopupMenuItem::new(locale::text(
                    "Auto continue (all sessions)",
                    "自动继续（组内全部会话）",
                    "自動繼續（組內全部會話）",
                ))
                .checked(auto_continue)
                .disabled(!editable)
                .on_click(move |_, _, cx| {
                    let _ = auto_continue_entity.update(cx, |this, cx| {
                        if is_focal {
                            this.set_session_group_auto_continue(
                                &auto_continue_id,
                                !auto_continue,
                                cx,
                            )
                        } else {
                            this.set_session_group_auto_continue_for_runtime(
                                &auto_continue_rt,
                                &auto_continue_id,
                                !auto_continue,
                                cx,
                            )
                        }
                    });
                }),
            )
            .separator()
            .item(
                PopupMenuItem::new(pin_label)
                    .icon(sidebar_icon("icons/vibex/pin.svg"))
                    .disabled(!editable)
                    .on_click(move |_, _, cx| {
                        let _ = pin_entity.update(cx, |this, cx| {
                            if is_focal {
                                this.toggle_session_group_pin(&pin_id, cx)
                            } else {
                                this.toggle_session_group_pin_for_runtime(&pin_rt, &pin_id, cx)
                            }
                        });
                    }),
            )
            .item(
                PopupMenuItem::new(locale::text("Rename", "重命名", "重新命名"))
                    .icon(sidebar_icon("icons/vibex/pencil.svg"))
                    .disabled(!editable)
                    .on_click(move |_, window, cx| {
                        let _ = rename_entity.update(cx, |this, cx| {
                            if is_focal {
                                this.begin_sidebar_group_rename(rename_id.clone(), window, cx)
                            } else {
                                this.begin_sidebar_group_rename_for_runtime(
                                    rename_rt.clone(),
                                    rename_id.clone(),
                                    window,
                                    cx,
                                )
                            }
                        });
                    }),
            )
            .when(has_clone_targets, |menu| {
                menu.item(
                    PopupMenuItem::new(locale::text(
                        "Clone Group to Instance",
                        "克隆会话组到实例",
                        "複製會話組到執行個體",
                    ))
                    .icon(sidebar_icon("icons/vibex/monitor.svg"))
                    .on_click(move |_, window, cx| {
                        let _ = clone_entity.update(cx, |this, cx| {
                            this.open_session_clone_dialog(
                                session_clone::CloneSourceRequest::Group(clone_group_id.clone()),
                                window,
                                cx,
                            )
                        });
                    }),
                )
            })
            .separator()
            .item(
                PopupMenuItem::new(locale::text(
                    "Dissolve session group",
                    "解散会话组",
                    "解散會話組",
                ))
                .icon(sidebar_icon("icons/vibex/layers.svg"))
                .disabled(!editable)
                .on_click(move |_, _, cx| {
                    let _ = dissolve_entity.update(cx, |this, cx| {
                        if is_focal {
                            this.dissolve_session_group(&dissolve_id, cx)
                        } else {
                            this.dissolve_session_group_for_runtime(&dissolve_rt, &dissolve_id, cx)
                        }
                    });
                }),
            )
            .item(
                PopupMenuItem::new(locale::text(
                    "Archive group and its sessions",
                    "归档会话组及其会话",
                    "封存會話組及其會話",
                ))
                .icon(sidebar_icon("icons/vibex/package.svg"))
                .disabled(!editable)
                .on_click(move |_, _, cx| {
                    let _ = archive_entity.update(cx, |this, cx| {
                        if is_focal {
                            this.archive_session_group(&archive_id, cx)
                        } else {
                            this.archive_session_group_for_runtime(&archive_rt, &archive_id, cx)
                        }
                    });
                }),
            )
            .item(
                PopupMenuItem::new(locale::text(
                    "Delete group and its sessions",
                    "删除会话组及其会话",
                    "刪除會話組及其會話",
                ))
                .icon(sidebar_icon("icons/vibex/trash-2.svg"))
                .disabled(!editable)
                .on_click(move |_, window, cx| {
                    let _ = delete_entity.update(cx, |this, cx| {
                        if is_focal {
                            this.confirm_delete_session_group(delete_id.clone(), window, cx)
                        } else {
                            this.confirm_delete_session_group_for_runtime(
                                delete_rt.clone(),
                                delete_id.clone(),
                                window,
                                cx,
                            )
                        }
                    });
                }),
            );
        menu
    }

    pub(in crate::app) fn render_sidebar_folder(
        &mut self,
        rt: &Rc<SidebarRuntimeRenderContext>,
        folder_id: String,
        project_id: Option<String>,
        children: Vec<AnyElement>,
        reorder_enabled: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some((folder_name, auto_archive_after_days)) = rt
            .org_view
            .organization
            .folder(&folder_id)
            .map(|folder| (folder.name.clone(), folder.auto_archive_after_days))
        else {
            return Empty.into_any_element();
        };
        let is_focal = rt.is_focal;
        let editable = rt.editable;
        let runtime_id = rt.runtime_id.clone();
        let batch_mode = self.sidebar_row_shows_batch_checkbox(&runtime_id, editable);
        let collapsed = rt
            .org_view
            .organization
            .collapsed_folder_ids
            .contains(&folder_id);
        let renaming = self.sidebar_rename_runtime_matches(&runtime_id)
            && self.sidebar_rename_target == Some(SidebarRenameTarget::Folder(folder_id.clone()));
        let hover_group = rt.scoped_id("sidebar-folder", &folder_id);
        // While this row's context menu is open the row keeps the hover wash,
        // the way a session row does, so the menu never leaves its own row
        // unmarked while the pointer sits on the menu.
        let context_menu_hovered = self.sidebar_context_menu_runtime_matches(&runtime_id)
            && self.sidebar_context_menu_target
                == Some(SidebarContextMenuTarget::Folder(folder_id.clone()));
        let click_folder_id = folder_id.clone();
        let click_rt_id = runtime_id.clone();
        let context_rt_id = runtime_id.clone();
        let context_folder_id = folder_id.clone();
        let context_folder_name = folder_name.clone();
        let context_project_id = project_id.clone();
        let context_workspace_id = rt
            .org_view
            .organization
            .folder(&folder_id)
            .and_then(|folder| folder.workspace_id.clone());
        let context_entity = cx.weak_entity();
        let menu_rt_id = runtime_id.clone();
        let menu_folder_id = folder_id.clone();
        let menu_folder_name = folder_name.clone();
        let menu_project_id = project_id.clone();
        let menu_workspace_id = context_workspace_id.clone();
        let menu_entity = cx.weak_entity();
        // Only a folder some project owns can hold a session, so only such a
        // folder offers to start one.
        let folder_starts_sessions = rt
            .org_view
            .organization
            .folder(&folder_id)
            .is_some_and(|folder| folder.project_id.is_some());
        let new_session_folder_id = folder_id.clone();
        let new_session_project_id = project_id
            .as_deref()
            .and_then(|id| ProjectId::parse(id).ok());
        let new_session_rt_id = runtime_id.clone();
        // The folder's checkbox speaks for everything the folder shows, and its
        // state is the selection the batch bar already holds. Both are resolved
        // for the whole pass in [`Self::sidebar_folder_batch_ids`] (focal) or
        // [`Self::sidebar_folder_batch_ids_by_runtime`] (non-focal).
        let folder_batch_ids = if batch_mode {
            if self.sidebar_runtime_uses_focal_live(&runtime_id) {
                self.sidebar_folder_batch_ids
                    .get(&folder_id)
                    .cloned()
                    .unwrap_or_default()
            } else {
                self.sidebar_folder_batch_ids_by_runtime
                    .get(&runtime_id)
                    .and_then(|map| map.get(&folder_id))
                    .cloned()
                    .unwrap_or_default()
            }
        } else {
            Vec::new()
        };
        let folder_has_sessions = !folder_batch_ids.is_empty();
        let folder_batch_state = if batch_mode && self.sidebar_batch_runtime_matches(&runtime_id) {
            sidebar_selection_state(&folder_batch_ids, &self.sidebar_state.selected_ids)
        } else {
            SidebarSelectionState::Unchecked
        };
        let rename_error = renaming
            .then(|| self.sidebar_rename_error.clone())
            .flatten();
        let Some(folder_scope) = rt.org_view.organization.folder_scope(&folder_id) else {
            return Empty.into_any_element();
        };
        // Root-scoped folders can be nested under other root folders, but every
        // level still shares the project column. Project/workspace-scoped
        // folders instead share the session column.
        let root_level_folder = folder_scope == SidebarOrganizationScope::Root;
        let folder_item = SidebarOrganizationItem::Folder(folder_id.clone());
        let drop_position =
            self.sidebar_organization_drop_position_for_runtime(&runtime_id, &folder_item, cx);
        let active_folder_drag = self
            .sidebar_folder_drag_state
            .as_ref()
            .is_some_and(|state| {
                cx.has_active_drag()
                    && state.runtime_id == runtime_id
                    && state.folder_id == folder_id
                    && state.scope == folder_scope
            });
        let drag_payload = SidebarFolderDrag {
            source_runtime_id: runtime_id.clone(),
            folder_id: folder_id.clone(),
            scope: folder_scope,
            label: folder_name.clone().into(),
        };
        let drag_entity = cx.weak_entity();
        let release_folder_id = folder_id.clone();
        let release_out_folder_id = folder_id.clone();
        let project_drop_folder_id = folder_id.clone();
        let project_drop_rt_id = runtime_id.clone();
        let session_drop_folder_id = folder_id.clone();
        let session_drop_rt_id = runtime_id.clone();
        let folder_drop_folder_id = folder_id.clone();
        let folder_drop_rt_id = runtime_id.clone();
        let group_drag_target_folder_id = folder_id.clone();
        let group_drag_target_rt_id = runtime_id.clone();
        let folder_hover_key =
            motion::hover_key("sidebar-folder", rt.scoped_hover_target(&folder_id));
        let folder_drop_into = drop_position == Some(SidebarOrganizationDropPosition::Into);
        let row_rest_background = if folder_drop_into {
            cx.theme().tokens.drop_target.into()
        } else if context_menu_hovered {
            theme::hover_wash(cx.theme().is_dark())
        } else {
            cx.theme().transparent
        };
        let row_owns_fill = folder_drop_into || context_menu_hovered || renaming;

        let row = div()
            .id(rt.scoped_id("sidebar-folder-row", &folder_id))
            .debug_selector({
                let selector = rt.debug_selector("sidebar-folder-row", &folder_id);
                move || selector.clone()
            })
            .group(hover_group.clone())
            .relative()
            .when(root_level_folder, |this| {
                this.left(px(SIDEBAR_ROW_ICON_SLOT_OVERHANG))
            })
            .h(px(32.0))
            .min_h(px(32.0))
            .w_full()
            .min_w_0()
            .cursor_pointer()
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .when(renaming, |this| {
                this.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            })
            .aria_expanded(!collapsed)
            .aria_label(folder_name.clone())
            .rounded(px(8.0))
            .bg(row_rest_background)
            .on_hover(motion::hover_track_row_listener(
                cx.entity_id(),
                SIDEBAR_SESSION_LIST_HOVER_TRACK,
                folder_hover_key.clone(),
                row_owns_fill,
            ))
            .on_prepaint(motion::hover_track_row_prepaint(
                SIDEBAR_SESSION_LIST_HOVER_TRACK,
                folder_hover_key,
                8.0,
                row_owns_fill,
            ))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.clear_sidebar_context_menu_target(cx);
                if renaming {
                    return;
                }
                let modifiers = event.modifiers();
                if editable
                    && !this.sidebar_row_shows_batch_checkbox(&click_rt_id, editable)
                    && event.click_count() >= 2
                    && !modifiers.shift
                    && !modifiers.control
                    && !modifiers.platform
                {
                    // Restore the expansion state toggled by the first click of the pair.
                    if is_focal {
                        this.toggle_sidebar_folder(&click_folder_id, cx);
                        this.begin_sidebar_folder_rename(click_folder_id.clone(), window, cx);
                    } else {
                        this.toggle_sidebar_folder_for_runtime(&click_rt_id, &click_folder_id, cx);
                        this.begin_sidebar_folder_rename_for_runtime(
                            click_rt_id.clone(),
                            click_folder_id.clone(),
                            window,
                            cx,
                        );
                    }
                    return;
                }
                if is_focal {
                    this.toggle_sidebar_folder(&click_folder_id, cx);
                } else {
                    this.toggle_sidebar_folder_for_runtime(&click_rt_id, &click_folder_id, cx);
                }
            }))
            .when_some(drop_position, |this, position| {
                this.when(position != SidebarOrganizationDropPosition::Into, |this| {
                    this.child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .h(px(2.0))
                            .bg(cx.theme().drag_border)
                            .map(|line| {
                                if position == SidebarOrganizationDropPosition::After {
                                    line.bottom_0()
                                } else {
                                    line.top_0()
                                }
                            }),
                    )
                })
            })
            .when(reorder_enabled && editable && !renaming, |this| {
                this.on_mouse_up(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.finish_sidebar_folder_drag(&release_folder_id, cx)
                    }),
                )
                .on_mouse_up_out(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.finish_sidebar_folder_drag(&release_out_folder_id, cx)
                    }),
                )
                .on_drag(drag_payload, move |drag, _, _, cx| {
                    cx.stop_propagation();
                    let _ =
                        drag_entity.update(cx, |this, cx| this.start_sidebar_folder_drag(drag, cx));
                    cx.new(|_| drag.clone())
                })
                .on_drag_move(cx.listener(
                    move |this, event: &DragMoveEvent<SidebarProjectDrag>, _, cx| {
                        if !event.bounds.contains(&event.event.position) {
                            return;
                        }
                        let drag = event.drag(cx);
                        if drag.source_runtime_id != project_drop_rt_id {
                            return;
                        }
                        let items = drag
                            .project_ids
                            .iter()
                            .cloned()
                            .map(SidebarOrganizationItem::Project)
                            .collect();
                        cx.stop_propagation();
                        let position = if event.event.position.y
                            < event.bounds.top() + px(SIDEBAR_FOLDER_DROP_EDGE_HEIGHT)
                        {
                            SidebarOrganizationDropPosition::Before
                        } else if event.event.position.y
                            > event.bounds.bottom() - px(SIDEBAR_FOLDER_DROP_EDGE_HEIGHT)
                        {
                            SidebarOrganizationDropPosition::After
                        } else {
                            SidebarOrganizationDropPosition::Into
                        };
                        this.set_sidebar_organization_drop_target_for_runtime(
                            project_drop_rt_id.clone(),
                            items,
                            SidebarOrganizationItem::Folder(project_drop_folder_id.clone()),
                            position,
                            cx,
                        );
                    },
                ))
                .on_drag_move(cx.listener(
                    move |this, event: &DragMoveEvent<SidebarSessionDrag>, _, cx| {
                        if !event.bounds.contains(&event.event.position) {
                            return;
                        }
                        let drag = event.drag(cx);
                        if drag.source_runtime_id != session_drop_rt_id {
                            return;
                        }
                        let items = drag
                            .session_ids
                            .iter()
                            .cloned()
                            .map(SidebarOrganizationItem::Session)
                            .collect();
                        cx.stop_propagation();
                        let position = if event.event.position.y
                            < event.bounds.top() + px(SIDEBAR_FOLDER_DROP_EDGE_HEIGHT)
                        {
                            SidebarOrganizationDropPosition::Before
                        } else if event.event.position.y
                            > event.bounds.bottom() - px(SIDEBAR_FOLDER_DROP_EDGE_HEIGHT)
                        {
                            SidebarOrganizationDropPosition::After
                        } else {
                            SidebarOrganizationDropPosition::Into
                        };
                        this.set_sidebar_organization_drop_target_for_runtime(
                            session_drop_rt_id.clone(),
                            items,
                            SidebarOrganizationItem::Folder(session_drop_folder_id.clone()),
                            position,
                            cx,
                        );
                    },
                ))
                .on_drag_move(cx.listener(
                    move |this, event: &DragMoveEvent<SidebarFolderDrag>, _, cx| {
                        if !event.bounds.contains(&event.event.position) {
                            return;
                        }
                        let drag = event.drag(cx);
                        if drag.source_runtime_id != folder_drop_rt_id {
                            return;
                        }
                        let drag_folder_id = drag.folder_id.clone();
                        cx.stop_propagation();
                        let position = if event.event.position.y
                            < event.bounds.top() + px(SIDEBAR_FOLDER_DROP_EDGE_HEIGHT)
                        {
                            SidebarOrganizationDropPosition::Before
                        } else if event.event.position.y
                            > event.bounds.bottom() - px(SIDEBAR_FOLDER_DROP_EDGE_HEIGHT)
                        {
                            SidebarOrganizationDropPosition::After
                        } else {
                            SidebarOrganizationDropPosition::Into
                        };
                        this.set_sidebar_organization_drop_target_for_runtime(
                            folder_drop_rt_id.clone(),
                            vec![SidebarOrganizationItem::Folder(drag_folder_id)],
                            SidebarOrganizationItem::Folder(folder_drop_folder_id.clone()),
                            position,
                            cx,
                        );
                    },
                ))
                .on_drag_move(cx.listener(
                    move |this, event: &DragMoveEvent<SidebarGroupDrag>, _, cx| {
                        if !event.bounds.contains(&event.event.position) {
                            return;
                        }
                        let drag = event.drag(cx);
                        if drag.source_runtime_id != group_drag_target_rt_id {
                            return;
                        }
                        let drag_group_id = drag.group_id.clone();
                        cx.stop_propagation();
                        let position = if event.event.position.y
                            < event.bounds.top() + px(SIDEBAR_FOLDER_DROP_EDGE_HEIGHT)
                        {
                            SidebarOrganizationDropPosition::Before
                        } else if event.event.position.y
                            > event.bounds.bottom() - px(SIDEBAR_FOLDER_DROP_EDGE_HEIGHT)
                        {
                            SidebarOrganizationDropPosition::After
                        } else {
                            SidebarOrganizationDropPosition::Into
                        };
                        this.set_sidebar_organization_drop_target_for_runtime(
                            group_drag_target_rt_id.clone(),
                            vec![SidebarOrganizationItem::Group(drag_group_id)],
                            SidebarOrganizationItem::Folder(group_drag_target_folder_id.clone()),
                            position,
                            cx,
                        );
                    },
                ))
            })
            .on_drop(cx.listener(|this, drag: &SidebarProjectDrag, _, cx| {
                this.finish_sidebar_project_drag(&drag.project_id, cx);
                cx.stop_propagation();
            }))
            .on_drop(cx.listener(|this, drag: &SidebarSessionDrag, _, cx| {
                this.finish_sidebar_session_drag(&drag.workspace_id, &drag.session_id, None, cx);
                cx.stop_propagation();
            }))
            .on_drop(cx.listener(|this, drag: &SidebarFolderDrag, _, cx| {
                this.finish_sidebar_folder_drag(&drag.folder_id, cx);
                cx.stop_propagation();
            }))
            // A folder files a group the way it files a session: the row itself
            // is the target, so its own drop is what commits the move.
            .on_drop(cx.listener(|this, drag: &SidebarGroupDrag, _, cx| {
                this.finish_sidebar_group_drag(&drag.group_id, cx);
                cx.stop_propagation();
            }))
            .when(active_folder_drag, |this| this.opacity(0.45))
            .child(
                h_flex()
                    // The menu hangs off the row's content, not off the row
                    // itself, so the row's right-click guard stops fall-through
                    // to the sidebar root menu without swallowing this trigger.
                    .id(rt.scoped_id("sidebar-folder-content", &folder_id))
                    .context_menu(move |menu, window, cx| {
                        Self::build_sidebar_folder_menu(
                            menu,
                            SidebarFolderMenuTarget {
                                runtime_id: context_rt_id.clone(),
                                is_focal,
                                editable,
                                folder_id: context_folder_id.clone(),
                                folder_name: context_folder_name.clone(),
                                project_id: context_project_id.clone(),
                                workspace_id: context_workspace_id.clone(),
                                auto_archive_after_days,
                            },
                            context_entity.clone(),
                            window,
                            cx,
                        )
                    })
                    .size_full()
                    .min_w_0()
                    .items_center()
                    .gap(px(if root_level_folder {
                        SIDEBAR_ICON_TITLE_GAP
                    } else {
                        0.0
                    }))
                    // The checkbox sits in the column the session rows share,
                    // so the folder icon yields the same leading strip they do.
                    .when(batch_mode, |this| this.pl(px(28.0)).pr_2())
                    .child(
                        h_flex()
                            .size(px(SIDEBAR_PROJECT_ICON_SLOT_SIZE))
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .child(
                                Icon::new(if collapsed {
                                    IconName::Folder
                                } else {
                                    IconName::FolderOpen
                                })
                                .size(px(SIDEBAR_LOGO_DISPLAY_SIZE))
                                .text_color(
                                    if auto_archive_after_days.is_some() {
                                        cx.theme().success
                                    } else {
                                        cx.theme().sidebar_foreground.opacity(0.72)
                                    },
                                ),
                            ),
                    )
                    .pr_1()
                    .text_color(cx.theme().sidebar_foreground.opacity(0.78))
                    .child(
                        h_flex()
                            .min_w_0()
                            .flex_1()
                            .items_center()
                            .gap(px(4.0))
                            .when(!renaming, |this| {
                                this.child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_sm()
                                        .font_medium()
                                        .child(folder_name.clone()),
                                )
                            })
                            .when(renaming, |this| {
                                this.child(
                                    Input::new(&self.sidebar_rename_input)
                                        .small()
                                        .h(px(24.0))
                                        .flex_1()
                                        .min_w_0(),
                                )
                            })
                            .child(
                                div()
                                    .size(px(SIDEBAR_LOGO_DISPLAY_SIZE))
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        Icon::new(if collapsed {
                                            IconName::ChevronRight
                                        } else {
                                            IconName::ChevronDown
                                        })
                                        .size(px(12.0)),
                                    ),
                            )
                            .when(!renaming, |this| this.child(div().flex_1()))
                            .when(!renaming && reorder_enabled && editable, |this| {
                                this.child(
                                    // A row, not a column: the actions sit side by
                                    // side, the way the project row's do.
                                    h_flex()
                                        .id(rt.scoped_raw_id(format!(
                                            "sidebar-folder-actions-{folder_id}"
                                        )))
                                        .flex_none()
                                        .h(px(24.0))
                                        .items_center()
                                        .gap(px(2.0))
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(|_, _, cx| cx.stop_propagation())
                                        .child({
                                            let menu_hover_key = rt.scoped_raw_id(format!(
                                                "sidebar-row-icon:folder-menu-{folder_id}"
                                            ));
                                            crate::animated_icon::hover_icon_wrapper(
                                                menu_hover_key.clone(),
                                                cx.entity_id(),
                                                Button::new(rt.scoped_raw_id(format!(
                                                    "sidebar-folder-menu-{folder_id}"
                                                )))
                                                .xsmall()
                                                .with_variant(sidebar_ghost_variant(cx))
                                                .compact()
                                                .size(px(24.0))
                                                .p(px(0.0))
                                                .child(
                                                    crate::animated_icon::AnimatedIcon::for_hover_key(
                                                        crate::animated_icon::AnimatedIconKind::Ellipsis,
                                                        menu_hover_key.as_ref(),
                                                    )
                                                    .size(px(12.0)),
                                                )
                                                .tooltip(locale::text(
                                                    "Folder Actions",
                                                    "文件夹操作",
                                                    "資料夾操作",
                                                ))
                                                .dropdown_menu(move |menu, window, cx| {
                                                    Self::build_sidebar_folder_menu(
                                                        menu,
                                                        SidebarFolderMenuTarget {
                                                            runtime_id: menu_rt_id.clone(),
                                                            is_focal,
                                                            editable,
                                                            folder_id: menu_folder_id.clone(),
                                                            folder_name: menu_folder_name.clone(),
                                                            project_id: menu_project_id.clone(),
                                                            workspace_id: menu_workspace_id.clone(),
                                                            auto_archive_after_days,
                                                        },
                                                        menu_entity.clone(),
                                                        window,
                                                        cx,
                                                    )
                                                })
                                                .anchor(gpui::Anchor::TopRight),
                                            )
                                        })
                                        .when(folder_starts_sessions, |this| {
                                            let new_session_label =
                                                sidebar_new_session_for_folder_label(
                                                    self.resolved_locale(),
                                                    &folder_name,
                                                );
                                            let new_hover_key = rt.scoped_raw_id(format!(
                                                "sidebar-row-icon:folder-new-{folder_id}"
                                            ));
                                            this.child(crate::animated_icon::hover_icon_wrapper(
                                                new_hover_key.clone(),
                                                cx.entity_id(),
                                                Button::new(rt.scoped_raw_id(format!(
                                                    "sidebar-folder-new-{folder_id}"
                                                )))
                                                .xsmall()
                                                .with_variant(sidebar_ghost_variant(cx))
                                                .compact()
                                                .w(px(24.0))
                                                .h(px(24.0))
                                                .p(px(0.0))
                                                .child(
                                                    crate::animated_icon::AnimatedIcon::for_hover_key(
                                                        crate::animated_icon::AnimatedIconKind::Plus,
                                                        new_hover_key.as_ref(),
                                                    )
                                                    .size(px(12.0)),
                                                )
                                                .accessibility_label(new_session_label.clone())
                                                .tooltip(new_session_label)
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        cx.stop_propagation();
                                                        if is_focal {
                                                            this.open_new_session_in_folder(
                                                                new_session_folder_id.clone(),
                                                                window,
                                                                cx,
                                                            );
                                                        } else if let Some(project_id) =
                                                            new_session_project_id.clone()
                                                        {
                                                            this.open_new_session_on_runtime_folder(
                                                                new_session_rt_id.clone(),
                                                                project_id,
                                                                new_session_folder_id.clone(),
                                                                window,
                                                                cx,
                                                            );
                                                        }
                                                    },
                                                )),
                                            ))
                                        })
                                        .invisible()
                                        .group_hover(&hover_group, |style| style.visible()),
                                )
                            }),
                    ),
            )
            .when(batch_mode, |this| {
                let batch_rt_id = runtime_id.clone();
                this.child(
                    div()
                        .id(rt.scoped_raw_id(format!("sidebar-folder-select-{folder_id}")))
                        .absolute()
                        .left_2()
                        .top(px(9.0))
                        .cursor_pointer()
                        .when(!folder_has_sessions, |this| {
                            this.opacity(0.35).cursor_not_allowed()
                        })
                        .child(sidebar_selection_indicator(folder_batch_state, cx))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if !folder_batch_ids.is_empty() {
                                this.toggle_batch_sessions_for_runtime(
                                    &batch_rt_id,
                                    folder_batch_ids.clone(),
                                    cx,
                                );
                            }
                        })),
                )
            });

        v_flex()
            .id(rt.scoped_id("sidebar-folder", &folder_id))
            .w_full()
            .min_w_0()
            .gap(px(2.0))
            .on_key_down(cx.listener(Self::on_sidebar_rename_key_down))
            .child(row)
            .when_some(rename_error, |this, error| {
                this.child(
                    div()
                        .pl_8()
                        .pr_2()
                        .text_xs()
                        .text_color(cx.theme().danger)
                        .child(locale::localize_error_message(&error)),
                )
            })
            .when(!collapsed && !children.is_empty(), |this| {
                this.child(
                    v_flex()
                        .relative()
                        .w_full()
                        .min_w_0()
                        // Keep session rows inside folders aligned with the
                        // session list directly under their project.
                        .gap(px(SIDEBAR_SESSION_CONTENT_GAP))
                        .pl(px(SIDEBAR_FOLDER_CHILD_INDENT))
                        .children(children)
                        .child(
                            div()
                                .absolute()
                                .top_0()
                                .bottom_0()
                                .left(px(SIDEBAR_FOLDER_TREE_GUIDE_OFFSET))
                                .w(px(1.0))
                                .bg(cx.theme().border.opacity(0.70)),
                        ),
                )
            })
            .into_any_element()
    }

    pub(in crate::app) fn render_sidebar_project_appearance_popover(
        &mut self,
        rt: &Rc<SidebarRuntimeRenderContext>,
        project_id: String,
        project_name: String,
        appearance: SidebarProjectAppearance,
        trigger: Button,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let runtime_id = rt.runtime_id.clone();
        let is_open = self.sidebar_project_appearance_popover_matches(&runtime_id, &project_id);
        let panel = is_open.then(|| {
            let entity = cx.weak_entity();
            let custom_logo_uploaded = appearance.custom_logo_file.is_some();
            let mut logo_buttons = Vec::with_capacity(SidebarProjectLogo::ALL.len());
            for logo in SidebarProjectLogo::ALL {
                let button_entity = entity.clone();
                let button_rt_id = runtime_id.clone();
                let button_project_id = project_id.clone();
                logo_buttons.push(
                    Button::new(rt.scoped_raw_id(format!(
                        "sidebar-project-logo-choice-{project_id}-{logo:?}"
                    )))
                    .xsmall()
                    .ghost()
                    .compact()
                    .w(px(26.0))
                    .h(px(26.0))
                    .selected(!custom_logo_uploaded && appearance.logo == logo)
                    .icon(
                        sidebar_project_logo_icon(logo)
                            .size(px(14.0))
                            .text_color(sidebar_project_logo_color(appearance.color, cx)),
                    )
                    .tooltip(sidebar_project_logo_label(logo))
                    .on_click(move |_, _, cx| {
                        let _ = button_entity.update(cx, |this, cx| {
                            this.set_sidebar_project_logo_for_runtime(
                                &button_rt_id,
                                button_project_id.clone(),
                                logo,
                                cx,
                            )
                        });
                    }),
                );
            }

            let upload_entity = entity.clone();
            let upload_rt_id = runtime_id.clone();
            let upload_project_id = project_id.clone();
            let upload_button =
                Button::new(rt.scoped_id("sidebar-project-logo-upload", &project_id))
                    .small()
                    .secondary()
                    .compact()
                    .flex_1()
                    .icon(Icon::default().path("icons/vibex/upload.svg"))
                    .label(if custom_logo_uploaded {
                        locale::text("Replace image", "替换图片", "替換圖片")
                    } else {
                        locale::text("Upload image", "上传图片", "上傳圖片")
                    })
                    .on_click(move |_, window, cx| {
                        let _ = upload_entity.update(cx, |this, cx| {
                            this.choose_sidebar_project_custom_logo_for_runtime(
                                upload_rt_id.clone(),
                                upload_project_id.clone(),
                                window,
                                cx,
                            )
                        });
                    });
            let clear_button = custom_logo_uploaded.then(|| {
                let clear_entity = entity.clone();
                let clear_rt_id = runtime_id.clone();
                let clear_project_id = project_id.clone();
                Button::new(rt.scoped_id("sidebar-project-logo-remove", &project_id))
                    .small()
                    .ghost()
                    .compact()
                    .icon(Icon::default().path("icons/vibex/trash-2.svg"))
                    .tooltip(locale::text(
                        "Remove uploaded image",
                        "移除上传图片",
                        "移除上傳圖片",
                    ))
                    .on_click(move |_, _, cx| {
                        let _ = clear_entity.update(cx, |this, cx| {
                            this.clear_sidebar_project_custom_logo_for_runtime(
                                &clear_rt_id,
                                clear_project_id.clone(),
                                cx,
                            )
                        });
                    })
            });

            let mut color_buttons = Vec::with_capacity(SidebarProjectLogoColor::ALL.len());
            for color in SidebarProjectLogoColor::ALL {
                let selected = appearance.color == color;
                let swatch_color = sidebar_project_logo_color(color, cx);
                let button_entity = entity.clone();
                let button_rt_id = runtime_id.clone();
                let button_project_id = project_id.clone();
                color_buttons.push(
                    Button::new(rt.scoped_raw_id(format!(
                        "sidebar-project-logo-color-{project_id}-{color:?}"
                    )))
                    .xsmall()
                    .ghost()
                    .compact()
                    .w(px(26.0))
                    .h(px(26.0))
                    .selected(selected)
                    .tooltip(sidebar_project_logo_color_label(color))
                    .child(
                        div()
                            .size(px(14.0))
                            .rounded_full()
                            .border_1()
                            .border_color(if selected {
                                cx.theme().foreground
                            } else {
                                cx.theme().border
                            })
                            .bg(swatch_color),
                    )
                    .on_click(move |_, _, cx| {
                        let _ = button_entity.update(cx, |this, cx| {
                            this.set_sidebar_project_logo_color_for_runtime(
                                &button_rt_id,
                                button_project_id.clone(),
                                color,
                                cx,
                            )
                        });
                    }),
                );
            }

            let auto_entity = entity.clone();
            let auto_rt_id = runtime_id.clone();
            let auto_project_id = project_id.clone();
            let auto_button = Button::new(rt.scoped_id("sidebar-project-logo-auto", &project_id))
                .xsmall()
                .ghost()
                .compact()
                .px_1p5()
                .label(locale::text("Auto", "自动", "自動"))
                .tooltip(locale::text(
                    "Pick an icon from the project name",
                    "根据项目名自动选择图标",
                    "依專案名稱自動選擇圖示",
                ))
                .on_click(move |_, _, cx| {
                    let _ = auto_entity.update(cx, |this, cx| {
                        this.auto_select_sidebar_project_logo_for_runtime(
                            &auto_rt_id,
                            auto_project_id.clone(),
                            cx,
                        )
                    });
                });
            let random_entity = entity.clone();
            let random_rt_id = runtime_id.clone();
            let random_project_id = project_id.clone();
            let random_button =
                Button::new(rt.scoped_id("sidebar-project-logo-random", &project_id))
                    .xsmall()
                    .ghost()
                    .compact()
                    .px_1p5()
                    .label(locale::text("Random", "随机", "隨機"))
                    .tooltip(locale::text(
                        "Pick a random icon",
                        "随机选择一个图标",
                        "隨機選擇一個圖示",
                    ))
                    .on_click(move |_, _, cx| {
                        let _ = random_entity.update(cx, |this, cx| {
                            this.randomize_sidebar_project_logo_for_runtime(
                                &random_rt_id,
                                random_project_id.clone(),
                                cx,
                            )
                        });
                    });

            v_flex()
                .w(px(260.0))
                .gap_3()
                .rounded(px(8.0))
                .border_1()
                .border_color(theme::popover_border_color(cx.theme()))
                .bg(cx.theme().popover)
                .p_3()
                .shadow_lg()
                .text_color(cx.theme().popover_foreground)
                .child(
                    v_flex()
                        .min_w_0()
                        .gap(px(2.0))
                        .child(div().text_sm().font_semibold().child(locale::text(
                            "Project logo",
                            "项目图标",
                            "專案圖示",
                        )))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(project_name),
                        ),
                )
                .child(
                    v_flex()
                        .gap_1()
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_medium()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(locale::text("Logo", "图标", "圖示")),
                                )
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap_0p5()
                                        .child(auto_button)
                                        .child(random_button),
                                ),
                        )
                        .child(
                            h_flex()
                                .w(px(240.0))
                                .flex_wrap()
                                .gap_1()
                                .children(logo_buttons),
                        ),
                )
                .child(
                    h_flex()
                        .w_full()
                        .gap_1()
                        .child(upload_button)
                        .when_some(clear_button, |this, button| this.child(button)),
                )
                .child(
                    v_flex()
                        .gap_1()
                        .child(
                            div()
                                .text_xs()
                                .font_medium()
                                .text_color(cx.theme().muted_foreground)
                                .child(locale::text("Color", "颜色", "顏色")),
                        )
                        .child(h_flex().gap_1().children(color_buttons)),
                )
        });

        let popover_project_id = project_id.clone();
        let popover_rt_id = runtime_id.clone();
        let mut popover = Popover::new(rt.scoped_id("sidebar-project-logo-popover", &project_id))
            .anchor(Anchor::TopLeft)
            .appearance(false)
            .open(is_open)
            .on_open_change(cx.listener(move |this, open: &bool, _, cx| {
                this.set_sidebar_project_appearance_popover_for_runtime(
                    Some(popover_rt_id.clone()),
                    (*open).then(|| popover_project_id.clone()),
                    cx,
                )
            }))
            .trigger(trigger);
        if let Some(panel) = panel {
            popover = popover.child(panel);
        }
        popover.into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn render_sidebar_project(
        &mut self,
        rt: &Rc<SidebarRuntimeRenderContext>,
        groups: &Rc<Vec<SidebarProjectProjection>>,
        project_index: usize,
        active: bool,
        reorder_enabled: bool,
        strings: &'static Strings,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_focal = rt.is_focal;
        let editable = rt.editable;
        let runtime_id = rt.runtime_id.clone();
        let batch_mode = self.sidebar_row_shows_batch_checkbox(&runtime_id, editable);
        let group = &groups[project_index];
        let project_id = group.project.id.clone();
        let project_id_string = project_id.as_str().to_string();
        let project_name = self.sidebar_project_display_name(&group.project);
        // The badge next to the project title reports the project's visible
        // session count, summed across every workspace (worktree) it owns.
        // When a sidebar filter is active, each workspace's summary reflects
        // the sessions surviving the filter; otherwise it reports the full total.
        let project_session_count = group
            .workspaces
            .iter()
            .map(|workspace| workspace.agent_summary.total)
            .sum::<usize>();
        // The trailing mark reports only the sessions that are running right
        // now, across every workspace (matching the active sidebar filter when
        // narrowed). It is hidden at zero so an idle project keeps a clean row.
        let project_running_session_count = group
            .workspaces
            .iter()
            .map(|workspace| workspace.agent_summary.running)
            .sum::<usize>();
        let Some(current_workspace) = group
            .workspaces
            .iter()
            .find(|workspace| workspace.workspace.mode == WorkspaceMode::CurrentCheckout)
            .or_else(|| group.workspaces.first())
            .map(|workspace| workspace.workspace.clone())
        else {
            return Empty.into_any_element();
        };
        let active_project_drag = self
            .sidebar_project_drag_state
            .clone()
            .filter(|state| cx.has_active_drag() && state.runtime_id == runtime_id);
        let project_was_collapsed = rt
            .org_view
            .collapsed_project_ids
            .contains(&project_id_string);
        // Worktree hierarchy is meaningful only for projects with Git-backed
        // workspaces. A non-Git project keeps the compact project/session tree
        // even when the global sidebar mode is set to Detailed.
        let detailed_hierarchy =
            sidebar_project_uses_detailed_hierarchy(rt.org_view.hierarchy_mode, &group.workspaces);
        let root_folder_drag_active =
            self.sidebar_folder_drag_state
                .as_ref()
                .is_some_and(|state| {
                    cx.has_active_drag()
                        && state.runtime_id == runtime_id
                        && state.scope == SidebarOrganizationScope::Root
                });
        let collapsed =
            active_project_drag.is_some() || root_folder_drag_active || project_was_collapsed;
        let project_session_ids = group
            .compact_sessions
            .iter()
            .map(|session| session.id.as_str().to_string())
            .collect::<Vec<_>>();
        let project_has_sessions = !project_session_ids.is_empty();
        let selection_state = if batch_mode && self.sidebar_batch_runtime_matches(&runtime_id) {
            sidebar_selection_state(&project_session_ids, &self.sidebar_state.selected_ids)
        } else {
            SidebarSelectionState::Unchecked
        };
        let hover_group: SharedString = rt.scoped_id("sidebar-project", &project_id_string);
        let project_item = SidebarOrganizationItem::Project(project_id_string.clone());
        let drag_project_ids = if is_focal {
            self.sidebar_drag_items(&project_item)
                .into_iter()
                .filter_map(|item| match item {
                    SidebarOrganizationItem::Project(id) => Some(id),
                    _ => None,
                })
                .collect::<Vec<_>>()
        } else {
            vec![project_id_string.clone()]
        };
        let organization_drop_position =
            self.sidebar_organization_drop_position_for_runtime(&runtime_id, &project_item, cx);
        let project_scope_drop_active = self.sidebar_organization_root_drop_active_for_runtime(
            &runtime_id,
            &SidebarOrganizationScope::Project(project_id_string.clone()),
            cx,
        );
        let active_drop_after = organization_drop_position
            .and_then(|position| match position {
                SidebarOrganizationDropPosition::Before => Some(false),
                SidebarOrganizationDropPosition::After => Some(true),
                SidebarOrganizationDropPosition::Into => None,
            })
            .or_else(|| {
                self.sidebar_project_drop_target
                    .as_ref()
                    .and_then(|target| {
                        (cx.has_active_drag()
                            && target.runtime_id == runtime_id
                            && target.project_id == project_id_string)
                            .then_some(target.after)
                    })
            });
        let click_project_id = project_id.clone();
        let click_project_item = project_item.clone();
        let click_rt_id = runtime_id.clone();
        let new_session_project_id = project_id.clone();
        let new_session_rt_id = runtime_id.clone();
        let batch_ids = project_session_ids.clone();
        let project_menu_target = SidebarProjectMenuTarget {
            runtime_id: runtime_id.clone(),
            is_focal,
            editable,
            project_id: project_id.clone(),
            project_name: project_name.clone(),
            project_search_name: group.project.name.clone(),
            import_workspace: (current_workspace.root_path.clone(), current_workspace.mode),
            auto_continue_enabled: if is_focal {
                self.project_auto_continue_enabled(&project_id)
            } else {
                rt.project_auto_continue_enabled(&project_id_string)
            },
        };
        let context_menu_target = project_menu_target.clone();
        let context_menu_entity = cx.weak_entity();
        let menu_entity = cx.weak_entity();
        let locale = self.resolved_locale();
        let project_actions_label = sidebar_project_actions_label(locale, &project_name);
        let new_session_label = sidebar_new_session_for_project_label(locale, &project_name);
        let project_toggle_label = if project_was_collapsed {
            locale::text("Expand project", "展开项目", "展開專案")
        } else {
            locale::text("Collapse project", "折叠项目", "摺疊專案")
        };
        let project_appearance =
            self.sidebar_project_appearance_for_runtime(&runtime_id, &project_id_string);
        let project_logo = sidebar_project_logo(
            &project_appearance,
            self.config.as_ref().map(|config| config.home_dir.as_path()),
            px(SIDEBAR_PROJECT_LOGO_DISPLAY_SIZE),
            cx,
        );
        let project_logo_popover = if editable {
            let project_logo_trigger = Button::new(
                rt.scoped_raw_id(format!("sidebar-project-logo-trigger-{project_id_string}")),
            )
            .xsmall()
            .ghost()
            .compact()
            .w(px(SIDEBAR_PROJECT_ICON_SLOT_SIZE))
            .h(px(SIDEBAR_PROJECT_ICON_SLOT_SIZE))
            .child(project_logo)
            .tooltip(locale::text(
                "Customize project logo",
                "自定义项目图标",
                "自訂專案圖示",
            ));
            self.render_sidebar_project_appearance_popover(
                rt,
                project_id_string.clone(),
                project_name.clone(),
                project_appearance,
                project_logo_trigger,
                cx,
            )
        } else {
            h_flex()
                .w(px(SIDEBAR_PROJECT_ICON_SLOT_SIZE))
                .h(px(SIDEBAR_PROJECT_ICON_SLOT_SIZE))
                .flex_none()
                .items_center()
                .justify_center()
                .child(project_logo)
                .into_any_element()
        };
        let project_session_count_badge = div()
            .size(px(20.0))
            .flex_none()
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .text_xs()
            .font_medium()
            .bg(cx.theme().muted.opacity(0.55))
            .text_color(cx.theme().muted_foreground)
            .child(project_session_count.to_string());
        let renaming = self.sidebar_rename_runtime_matches(&runtime_id)
            && self.sidebar_rename_target == Some(SidebarRenameTarget::Project(project_id.clone()));
        let rename_error = renaming
            .then(|| self.sidebar_rename_error.clone())
            .flatten();
        // The running count owns the row's trailing edge, the slot the hover
        // action cluster paints over, so it yields to that cluster exactly the
        // way a session row's status column does. A project with nothing
        // running renders no mark at all.
        //
        // The row ends at the list's right edge, so the inset that keeps a
        // session row's metadata off that edge is the same inset here.
        let project_running_session_mark =
            (!renaming && project_running_session_count > 0).then(|| {
                div()
                    .id(rt.scoped_raw_id(format!("sidebar-project-running-{project_id_string}")))
                    .absolute()
                    .right_2()
                    .top_0()
                    .h(px(32.0))
                    .flex()
                    .items_center()
                    .text_xs()
                    .text_color(cx.theme().sidebar_foreground.opacity(0.48))
                    .when(!batch_mode, |this| {
                        this.group_hover(&hover_group, |style| style.invisible())
                    })
                    .child(format!(
                        "{} {}",
                        project_running_session_count,
                        locale::text("running", "运行中", "執行中")
                    ))
            });
        // While this row's context menu is open the row keeps the hover wash,
        // even after the pointer travels onto the menu: the highlight is what
        // tells the reader which row the menu's commands act on.
        let context_menu_hovered = self.sidebar_context_menu_runtime_matches(&runtime_id)
            && self.sidebar_context_menu_target
                == Some(SidebarContextMenuTarget::Project(project_id_string.clone()));
        let drag_target_project_id = project_id_string.clone();
        let drag_target_rt_id = runtime_id.clone();
        let folder_drag_target_project_id = project_id_string.clone();
        let folder_drag_target_rt_id = runtime_id.clone();
        let session_root_target_project_id = project_id_string.clone();
        let session_root_target_rt_id = runtime_id.clone();
        let project_root_target_project_id = project_id_string.clone();
        let project_root_target_rt_id = runtime_id.clone();
        let project_hover_key = motion::hover_key(
            "sidebar-project",
            rt.scoped_hover_target(&project_id_string),
        );
        let row_rest_background = if project_scope_drop_active {
            cx.theme().tokens.drop_target.into()
        } else if context_menu_hovered {
            theme::hover_wash(cx.theme().is_dark())
        } else {
            cx.theme().transparent
        };
        let row_owns_fill = project_scope_drop_active || context_menu_hovered || renaming;
        let project_row_selector = rt.debug_selector("sidebar-project-row", &project_id_string);
        let project_row = div()
            .id(rt.scoped_raw_id(format!("sidebar-project-row-{project_id_string}")))
            .debug_selector(move || project_row_selector.clone())
            .group(hover_group.clone())
            .relative()
            // The icon slot overhangs the list, but the row still has to end at
            // the list's right edge: a negative start margin makes the
            // stretched row that much wider, so the row keeps its logo overhung
            // while its trailing edge reaches the same edge every session row's
            // trailing metadata is measured against.
            .ml(px(SIDEBAR_ROW_ICON_SLOT_OVERHANG))
            .h(px(32.0))
            .min_h(px(32.0))
            .min_w_0()
            .cursor_pointer()
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .when(renaming, |this| {
                this.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            })
            .rounded(px(8.0))
            .bg(row_rest_background)
            .on_hover(motion::hover_track_row_listener(
                cx.entity_id(),
                SIDEBAR_SESSION_LIST_HOVER_TRACK,
                project_hover_key.clone(),
                row_owns_fill,
            ))
            .on_prepaint(motion::hover_track_row_prepaint(
                SIDEBAR_SESSION_LIST_HOVER_TRACK,
                project_hover_key,
                8.0,
                row_owns_fill,
            ))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.clear_sidebar_context_menu_target(cx);
                if renaming {
                    return;
                }
                if !batch_mode {
                    let modifiers = event.modifiers();
                    if editable
                        && event.click_count() >= 2
                        && !modifiers.shift
                        && !modifiers.control
                        && !modifiers.platform
                    {
                        // Restore the expansion state toggled by the first click of the pair.
                        if is_focal {
                            this.toggle_sidebar_project(click_project_id.as_str(), cx);
                            this.begin_sidebar_project_rename(click_project_id.clone(), window, cx);
                        } else {
                            this.toggle_sidebar_project_for_runtime(
                                &click_rt_id,
                                click_project_id.as_str(),
                                cx,
                            );
                            this.begin_sidebar_project_rename_for_runtime(
                                click_rt_id.clone(),
                                click_project_id.clone(),
                                window,
                                cx,
                            );
                        }
                        return;
                    }
                    if is_focal
                        && this.update_sidebar_move_selection(
                            click_project_item.clone(),
                            modifiers.shift,
                            modifiers.control || modifiers.platform,
                            cx,
                        )
                    {
                        return;
                    }
                }
                if is_focal {
                    this.activate_and_toggle_project(click_project_id.clone(), cx)
                } else {
                    this.toggle_sidebar_project_for_runtime(
                        &click_rt_id,
                        click_project_id.as_str(),
                        cx,
                    )
                }
            }))
            .when(editable, |this| {
                this.on_drag_move(cx.listener(
                    move |this, event: &DragMoveEvent<SidebarProjectDrag>, _, cx| {
                        let position = event.event.position;
                        let inside_target = position.x
                            >= event.bounds.left() - px(SIDEBAR_DRAG_HORIZONTAL_SLOP)
                            && position.x
                                <= event.bounds.right() + px(SIDEBAR_DRAG_HORIZONTAL_SLOP)
                            && position.y
                                >= event.bounds.top() - px(SIDEBAR_PROJECT_REORDER_GAP / 2.0)
                            && position.y
                                <= event.bounds.bottom() + px(SIDEBAR_PROJECT_REORDER_GAP / 2.0);
                        if !inside_target {
                            return;
                        }
                        let drag = event.drag(cx).clone();
                        if drag.source_runtime_id != drag_target_rt_id {
                            return;
                        }
                        cx.stop_propagation();
                        if !drag.project_ids.contains(&drag_target_project_id) {
                            this.preview_sidebar_project_reorder(
                                &drag,
                                &drag_target_project_id,
                                position.y >= event.bounds.center().y,
                                cx,
                            );
                        }
                    },
                ))
                .on_drag_move(cx.listener(
                    move |this, event: &DragMoveEvent<SidebarFolderDrag>, _, cx| {
                        if !event.bounds.contains(&event.event.position) {
                            return;
                        }
                        let drag = event.drag(cx);
                        if drag.source_runtime_id != folder_drag_target_rt_id {
                            return;
                        }
                        let drag_scope = drag.scope.clone();
                        let drag_folder_id = drag.folder_id.clone();
                        cx.stop_propagation();
                        let project_scope = SidebarOrganizationScope::Project(
                            folder_drag_target_project_id.clone(),
                        );
                        if drag_scope == project_scope {
                            this.set_sidebar_organization_root_drop_target_for_runtime(
                                folder_drag_target_rt_id.clone(),
                                vec![SidebarOrganizationItem::Folder(drag_folder_id)],
                                project_scope,
                                cx,
                            );
                        } else {
                            this.set_sidebar_organization_drop_target_for_runtime(
                                folder_drag_target_rt_id.clone(),
                                vec![SidebarOrganizationItem::Folder(drag_folder_id)],
                                SidebarOrganizationItem::Project(
                                    folder_drag_target_project_id.clone(),
                                ),
                                if event.event.position.y >= event.bounds.center().y {
                                    SidebarOrganizationDropPosition::After
                                } else {
                                    SidebarOrganizationDropPosition::Before
                                },
                                cx,
                            );
                        }
                    },
                ))
                .on_drag_move(cx.listener(
                    move |this, event: &DragMoveEvent<SidebarSessionDrag>, _, cx| {
                        if !event.bounds.contains(&event.event.position) {
                            return;
                        }
                        let drag = event.drag(cx);
                        if drag.source_runtime_id != session_root_target_rt_id {
                            return;
                        }
                        let moving = drag
                            .session_ids
                            .iter()
                            .cloned()
                            .map(SidebarOrganizationItem::Session)
                            .collect();
                        cx.stop_propagation();
                        this.set_sidebar_organization_root_drop_target_for_runtime(
                            session_root_target_rt_id.clone(),
                            moving,
                            SidebarOrganizationScope::Project(
                                session_root_target_project_id.clone(),
                            ),
                            cx,
                        );
                    },
                ))
                // A group belongs to this project, so the project row is where a
                // group dropped outside every folder is rooted.
                .on_drag_move(cx.listener(
                    move |this, event: &DragMoveEvent<SidebarGroupDrag>, _, cx| {
                        if !event.bounds.contains(&event.event.position) {
                            return;
                        }
                        let drag = event.drag(cx);
                        if drag.source_runtime_id != project_root_target_rt_id {
                            return;
                        }
                        let drag_group_id = drag.group_id.clone();
                        cx.stop_propagation();
                        this.set_sidebar_organization_root_drop_target_for_runtime(
                            project_root_target_rt_id.clone(),
                            vec![SidebarOrganizationItem::Group(drag_group_id)],
                            SidebarOrganizationScope::Project(
                                project_root_target_project_id.clone(),
                            ),
                            cx,
                        );
                    },
                ))
            })
            .child(
                h_flex()
                    // The menu hangs off the row's content, not off the row
                    // itself, so the row's right-click guard stops fall-through
                    // to the sidebar root menu without swallowing this trigger.
                    .id(rt.scoped_raw_id(format!("sidebar-project-content-{project_id_string}")))
                    .context_menu(move |menu, window, cx| {
                        Self::build_sidebar_project_menu(
                            menu,
                            context_menu_target.clone(),
                            strings,
                            context_menu_entity.clone(),
                            window,
                            cx,
                        )
                    })
                    .size_full()
                    .min_w_0()
                    .items_center()
                    .gap(px(SIDEBAR_ICON_TITLE_GAP))
                    .when(batch_mode, |this| this.pl(px(28.0)).pr_2())
                    .when(!batch_mode && !renaming, |this| {
                        this.pr(px(if editable { 92.0 } else { 32.0 }))
                    })
                    .when(!batch_mode && renaming, |this| this.pr_2())
                    .text_color(if active {
                        cx.theme().sidebar_foreground
                    } else {
                        cx.theme().sidebar_foreground.opacity(0.78)
                    })
                    .child(project_logo_popover)
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap_1()
                            .when(!renaming, |this| {
                                this.child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_base()
                                        .font_semibold()
                                        .child(project_name.clone()),
                                )
                                .child(project_session_count_badge)
                            })
                            .when(renaming, |this| {
                                this.child(
                                    Input::new(&self.sidebar_rename_input)
                                        .small()
                                        .h(px(24.0))
                                        .flex_1()
                                        .min_w_0()
                                        .disabled(self.project_rename_pending),
                                )
                            }),
                    ),
            )
            .when_some(project_running_session_mark, |this, mark| this.child(mark))
            .when(batch_mode, |this| {
                let batch_rt_id = runtime_id.clone();
                this.child(
                    div()
                        .id(rt.scoped_raw_id(format!("sidebar-project-select-{project_id_string}")))
                        .absolute()
                        .left_2()
                        .top(px(9.0))
                        .cursor_pointer()
                        .when(!project_has_sessions, |this| {
                            this.opacity(0.35).cursor_not_allowed()
                        })
                        .child(sidebar_selection_indicator(selection_state, cx))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if !batch_ids.is_empty() {
                                this.toggle_batch_sessions_for_runtime(
                                    &batch_rt_id,
                                    batch_ids.clone(),
                                    cx,
                                );
                            }
                        })),
                )
            })
            .when(!batch_mode && !renaming, |this| {
                this.child(
                    h_flex()
                        .id(rt
                            .scoped_raw_id(format!("sidebar-project-actions-{project_id_string}")))
                        .absolute()
                        // The row reaches the list's right edge, so the same
                        // inset the session rows' action cluster uses keeps the
                        // two trailing edges in line.
                        .right_1()
                        .top_1()
                        .h(px(24.0))
                        .items_center()
                        .gap(px(2.0))
                        .invisible()
                        .group_hover(&hover_group, |style| style.visible())
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(
                            Button::new(rt.scoped_raw_id(format!(
                                "sidebar-project-toggle-{project_id_string}"
                            )))
                            .xsmall()
                            .with_variant(sidebar_ghost_variant(cx))
                            .compact()
                            .w(px(24.0))
                            .h(px(24.0))
                            .icon(if project_was_collapsed {
                                IconName::ChevronRight
                            } else {
                                IconName::ChevronDown
                            })
                            .tooltip(project_toggle_label)
                            .on_click(cx.listener({
                                let toggle_project_id = project_id_string.clone();
                                let toggle_rt_id = runtime_id.clone();
                                move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    if is_focal {
                                        this.toggle_sidebar_project(&toggle_project_id, cx);
                                    } else {
                                        this.toggle_sidebar_project_for_runtime(
                                            &toggle_rt_id,
                                            &toggle_project_id,
                                            cx,
                                        );
                                    }
                                }
                            })),
                        )
                        .when(editable, |this| {
                            let menu_hover_key = rt.scoped_raw_id(format!(
                                "sidebar-row-icon:project-menu-{project_id_string}"
                            ));
                            let new_hover_key = rt.scoped_raw_id(format!(
                                "sidebar-row-icon:project-new-{project_id_string}"
                            ));
                            this.child(crate::animated_icon::hover_icon_wrapper(
                                menu_hover_key.clone(),
                                cx.entity_id(),
                                Button::new(rt.scoped_raw_id(format!(
                                    "sidebar-project-menu-{project_id_string}"
                                )))
                                .xsmall()
                                .with_variant(sidebar_ghost_variant(cx))
                                .compact()
                                .w(px(24.0))
                                .h(px(24.0))
                                .p(px(0.0))
                                .child(
                                    crate::animated_icon::AnimatedIcon::for_hover_key(
                                        crate::animated_icon::AnimatedIconKind::Ellipsis,
                                        menu_hover_key.as_ref(),
                                    )
                                    .size(px(12.0)),
                                )
                                .tooltip(project_actions_label)
                                .dropdown_menu(move |menu, window, cx| {
                                    Self::build_sidebar_project_menu(
                                        menu,
                                        project_menu_target.clone(),
                                        strings,
                                        menu_entity.clone(),
                                        window,
                                        cx,
                                    )
                                })
                                .anchor(gpui::Anchor::TopRight),
                            ))
                            .child(
                                crate::animated_icon::hover_icon_wrapper(
                                    new_hover_key.clone(),
                                    cx.entity_id(),
                                    Button::new(rt.scoped_raw_id(format!(
                                        "sidebar-project-new-{project_id_string}"
                                    )))
                                    .xsmall()
                                    .with_variant(sidebar_ghost_variant(cx))
                                    .compact()
                                    .w(px(24.0))
                                    .h(px(24.0))
                                    .p(px(0.0))
                                    .child(
                                        crate::animated_icon::AnimatedIcon::for_hover_key(
                                            crate::animated_icon::AnimatedIconKind::Plus,
                                            new_hover_key.as_ref(),
                                        )
                                        .size(px(12.0)),
                                    )
                                    .tooltip(new_session_label)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        if is_focal {
                                            this.open_new_session(
                                                Some(NewSessionOpenTarget::Project(
                                                    new_session_project_id.clone(),
                                                )),
                                                window,
                                                cx,
                                            )
                                        } else {
                                            this.open_new_session_on_runtime_project(
                                                new_session_rt_id.clone(),
                                                new_session_project_id.clone(),
                                                window,
                                                cx,
                                            )
                                        }
                                    })),
                                ),
                            )
                        }),
                )
            });

        let mut session_elements = Vec::new();
        if !collapsed {
            if detailed_hierarchy {
                session_elements.extend(self.render_sidebar_project_children(
                    rt,
                    groups,
                    project_index,
                    None,
                    false,
                    true,
                    reorder_enabled,
                    strings,
                    0,
                    cx,
                ));
                for workspace_index in 0..group.workspaces.len() {
                    session_elements.push(self.render_sidebar_workspace(
                        rt,
                        groups,
                        project_index,
                        workspace_index,
                        reorder_enabled,
                        strings,
                        cx,
                    ));
                }
            } else {
                session_elements = self.render_sidebar_project_children(
                    rt,
                    groups,
                    project_index,
                    None,
                    true,
                    false,
                    reorder_enabled,
                    strings,
                    0,
                    cx,
                );
                if session_elements.is_empty() {
                    session_elements.push(sidebar_empty_sessions(strings, cx));
                }
            }
        }

        let drag_payload = SidebarProjectDrag {
            source_runtime_id: runtime_id.clone(),
            project_id: project_id_string.clone(),
            project_ids: drag_project_ids,
            label: project_name.into(),
        };
        let reorder_offset = active_project_drag
            .as_ref()
            .filter(|drag| drag.flat_preview_enabled)
            .and_then(|drag| {
                sidebar_reorder_row_offset(
                    &drag.original_ids,
                    &drag.preview_ids,
                    &project_id_string,
                )
            })
            .map(|rows| {
                px(rows as f32 * (SIDEBAR_REORDER_ROW_HEIGHT + SIDEBAR_PROJECT_REORDER_GAP))
            });
        let reorder_animation_id = active_project_drag
            .as_ref()
            .zip(
                self.sidebar_project_drop_target
                    .as_ref()
                    .filter(|target| target.runtime_id == runtime_id),
            )
            .map(|(drag, target)| {
                format!(
                    "sidebar-project-reorder-{}-{}-{}-{}-{}",
                    runtime_id, drag.project_id, target.project_id, target.after, project_id_string
                )
            });
        let drag_entity = cx.weak_entity();
        let release_project_id = project_id_string.clone();
        let release_out_project_id = project_id_string.clone();
        let project_being_dragged = active_project_drag
            .as_ref()
            .is_some_and(|drag| drag.project_ids.contains(&project_id_string));
        let project = v_flex()
            .id(rt.scoped_raw_id(format!("sidebar-project-{project_id_string}")))
            .relative()
            .w_full()
            .min_w_0()
            .gap(px(SIDEBAR_PROJECT_CONTENT_GAP))
            .on_key_down(cx.listener(Self::on_sidebar_rename_key_down))
            .when_some(active_drop_after, |this, after| {
                this.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .h(px(2.0))
                        .bg(cx.theme().drag_border)
                        .map(|line| if after { line.bottom_0() } else { line.top_0() }),
                )
            })
            .when(reorder_enabled && editable && !renaming, |this| {
                this.on_mouse_up(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.finish_sidebar_project_drag(&release_project_id, cx);
                    }),
                )
                .on_mouse_up_out(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.finish_sidebar_project_drag(&release_out_project_id, cx);
                    }),
                )
                .on_drag(drag_payload, move |drag, cursor_offset, _, cx| {
                    cx.stop_propagation();
                    let _ = drag_entity.update(cx, |this, cx| {
                        this.start_sidebar_project_drag(
                            drag,
                            f32::from(cursor_offset.y),
                            project_was_collapsed,
                            cx,
                        );
                    });
                    cx.new(|_| drag.clone())
                })
            })
            .on_drop(cx.listener(|this, drag: &SidebarProjectDrag, _, cx| {
                this.finish_sidebar_project_drag(&drag.project_id, cx);
                cx.stop_propagation();
            }))
            .on_drop(cx.listener(|this, drag: &SidebarSessionDrag, _, cx| {
                this.finish_sidebar_session_drag(&drag.workspace_id, &drag.session_id, None, cx);
                cx.stop_propagation();
            }))
            .on_drop(cx.listener(|this, drag: &SidebarFolderDrag, _, cx| {
                this.finish_sidebar_folder_drag(&drag.folder_id, cx);
                cx.stop_propagation();
            }))
            .on_drop(cx.listener(|this, drag: &SidebarWorkspaceDrag, _, cx| {
                this.finish_sidebar_workspace_drag(&drag.project_id, &drag.workspace_id, cx);
                cx.stop_propagation();
            }))
            .on_drop(cx.listener(|this, drag: &SidebarGroupDrag, _, cx| {
                this.finish_sidebar_group_drag(&drag.group_id, cx);
                cx.stop_propagation();
            }))
            .when(project_being_dragged, |this| this.opacity(0.45))
            .child(project_row)
            .when_some(rename_error, |this, error| {
                this.child(
                    div()
                        .pl_8()
                        .pr_2()
                        .text_xs()
                        .text_color(cx.theme().danger)
                        .child(locale::localize_error_message(&error)),
                )
            })
            .when(!collapsed, |this| {
                this.child(
                    v_flex()
                        .w_full()
                        .min_w_0()
                        .gap(px(SIDEBAR_SESSION_CONTENT_GAP))
                        .when(!detailed_hierarchy, |this| {
                            this.pl(px(SIDEBAR_SESSION_VIEW_INDENT))
                        })
                        .children(session_elements),
                )
            });
        if let (Some(offset), Some(animation_id)) = (reorder_offset, reorder_animation_id) {
            Transition::new(SIDEBAR_REORDER_TRANSITION_DURATION)
                .ease(motion::EASE_RESORT.easing())
                .slide_y(offset, px(0.0))
                .apply(project, animation_id)
                .into_any_element()
        } else {
            project.into_any_element()
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn render_sidebar_workspace(
        &mut self,
        rt: &Rc<SidebarRuntimeRenderContext>,
        groups: &Rc<Vec<SidebarProjectProjection>>,
        project_index: usize,
        workspace_index: usize,
        reorder_enabled: bool,
        strings: &'static Strings,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_focal = rt.is_focal;
        let editable = rt.editable;
        let runtime_id = rt.runtime_id.clone();
        let projection = &groups[project_index].workspaces[workspace_index];
        let workspace = projection.workspace.clone();
        let workspace_id = workspace.id.as_str().to_string();
        let project_id = workspace.project_id.as_str().to_string();
        let branch = projection
            .context
            .branch
            .clone()
            .unwrap_or_else(|| locale::text("No branch", "无分支", "無分支").to_string());
        let branch_name = sidebar_workspace_branch_name(&branch).to_string();
        let workspace_title = if workspace.mode == WorkspaceMode::VibexWorktree {
            rt.org_view
                .worktree_titles
                .get(&workspace_id)
                .cloned()
                .unwrap_or_else(|| branch_name.clone())
        } else {
            branch_name.clone()
        };
        let managed_worktree = workspace.mode == WorkspaceMode::VibexWorktree;
        let lifecycle_state = projection.context.worktree_lifecycle_state;
        let collapsed = rt.org_view.collapsed_workspace_ids.contains(&workspace_id);
        let selected = is_focal
            && self.ui_state.workbench.selected_workspace_id.as_deref()
                == Some(workspace_id.as_str());
        let workspace_for_click = workspace.clone();
        let click_rt_id = runtime_id.clone();
        let workspace_for_new = workspace.id.clone();
        let new_session_project_id = workspace.project_id.clone();
        let new_session_rt_id = runtime_id.clone();
        let workspace_for_folder = workspace.id.clone();
        let project_for_folder = workspace.project_id.clone();
        let hover_group: SharedString = rt.scoped_id("sidebar-workspace", &workspace_id);
        let tooltip_branch = branch.clone();
        let workspace_offset = SIDEBAR_ROW_ICON_SLOT_OVERHANG;
        let workspace_title_color = if selected {
            cx.theme().sidebar_foreground
        } else {
            cx.theme().sidebar_foreground.opacity(0.72)
        };
        let card_focused = !collapsed && selected;
        let card_border_color = if card_focused {
            sidebar_workspace_focus_border(cx.theme().sidebar_accent, cx.theme().is_dark())
        } else {
            cx.theme().transparent
        };
        let lifecycle_error = lifecycle_state.is_some_and(|state| {
            matches!(
                state,
                WorktreeLifecycleDisplayState::NeedsResolution
                    | WorktreeLifecycleDisplayState::Aborting
                    | WorktreeLifecycleDisplayState::Failed
                    | WorktreeLifecycleDisplayState::NeedsAttention
            )
        });
        let lifecycle_running = lifecycle_state.is_some_and(|state| {
            matches!(
                state,
                WorktreeLifecycleDisplayState::Reviewing
                    | WorktreeLifecycleDisplayState::Queued
                    | WorktreeLifecycleDisplayState::Merging
                    | WorktreeLifecycleDisplayState::Aborting
                    | WorktreeLifecycleDisplayState::Archiving
                    | WorktreeLifecycleDisplayState::Restoring
                    | WorktreeLifecycleDisplayState::Discarding
            )
        });
        let (has_unread_completion, awaiting_user, turn_pending) =
            if is_focal && self.sessions_loaded {
                let session_belongs_to_workspace = |session: &AgentSession| {
                    session.workspace_id == workspace.id
                        || (session.project_id == workspace.project_id
                            && session.workspace_root == workspace.root_path
                            && session.workspace_mode == workspace.mode)
                };
                let has_unread = self.sessions.iter().any(|session| {
                    session.deleted_at_ms.is_none()
                        && !session_display_state_suppresses_unread(session.display_state())
                        && self
                            .unread_agent_completion_session_ids
                            .contains(session.id.as_str())
                        && session_belongs_to_workspace(session)
                });
                let awaiting = self.sessions.iter().any(|session| {
                    session.deleted_at_ms.is_none()
                        && session_awaits_user_input(
                            session.display_state(),
                            &self.pending_user_request_ids,
                            session.id.as_str(),
                        )
                        && session_belongs_to_workspace(session)
                });
                // A locally dispatched turn keeps the workspace busy while its runtime
                // is still being prepared, even though the authoritative summary has
                // not counted the session as running yet.
                let pending = self.sessions.iter().any(|session| {
                    session.deleted_at_ms.is_none()
                        && self
                            .pending_agent_turn_session_ids
                            .contains(session.id.as_str())
                        && session_belongs_to_workspace(session)
                });
                (has_unread, awaiting, pending)
            } else {
                let has_unread = projection.sessions.iter().any(|session| {
                    session.deleted_at_ms.is_none()
                        && !session_display_state_suppresses_unread(session.display_state())
                        && rt.org_view.unread_session_ids.contains(session.id.as_str())
                });
                let awaiting = projection.sessions.iter().any(|session| {
                    session.deleted_at_ms.is_none()
                        && session.display_state() == AgentSessionState::NeedsInput
                });
                (has_unread, awaiting, false)
            };
        let workspace_status = sidebar_workspace_status(
            projection.agent_summary,
            lifecycle_running,
            lifecycle_error,
            has_unread_completion,
            awaiting_user,
            turn_pending,
        );
        // A worktree row stands for sessions whose auto-continue preferences can
        // disagree, so it never claims the green activity mark; only a group
        // carrying one flag for all of its members can.
        let status_indicator = sidebar_aggregate_status_indicator(workspace_status, false, cx);
        let workspace_menu_entity = cx.weak_entity();
        let workspace_menu_rt_id = runtime_id.clone();
        let workspace_menu_branch = branch.clone();
        let workspace_menu_project_id = project_for_folder.clone();
        let workspace_menu_workspace_id = workspace_for_folder.clone();
        let active_workspace_drag = self.sidebar_workspace_drag_state.clone().filter(|drag| {
            cx.has_active_drag() && drag.runtime_id == runtime_id && drag.project_id == project_id
        });
        let workspace_drop_after = self
            .sidebar_workspace_drop_target
            .as_ref()
            .filter(|target| target.runtime_id == runtime_id && target.workspace_id == workspace_id)
            .map(|target| target.after);
        let workspace_drag_payload = SidebarWorkspaceDrag {
            source_runtime_id: runtime_id.clone(),
            workspace_id: workspace_id.clone(),
            project_id: project_id.clone(),
            label: workspace_title.clone().into(),
        };
        let workspace_drag_entity = cx.weak_entity();
        let workspace_drag_target_rt_id = runtime_id.clone();
        let workspace_drag_target_id = workspace_id.clone();
        let workspace_drag_target_project_id = project_id.clone();
        let release_workspace_id = workspace_id.clone();
        let release_workspace_project_id = project_id.clone();
        let release_out_workspace_id = workspace_id.clone();
        let release_out_workspace_project_id = project_id.clone();
        let workspace_edit_id = workspace.id.clone();
        let workspace_edit_title = workspace_title.clone();
        let workspace_edit_branch = branch.clone();
        let workspace_delete = workspace.clone();
        let workspace_delete_title = workspace_title.clone();
        let workspace_reorder_offset = active_workspace_drag
            .as_ref()
            .and_then(|drag| {
                sidebar_reorder_row_offset(&drag.original_ids, &drag.preview_ids, &workspace_id)
            })
            .map(|rows| {
                px(rows as f32 * (SIDEBAR_WORKSPACE_ROW_HEIGHT + SIDEBAR_WORKSPACE_REORDER_GAP))
            });
        let workspace_reorder_animation_id = active_workspace_drag
            .as_ref()
            .zip(
                self.sidebar_workspace_drop_target
                    .as_ref()
                    .filter(|target| target.runtime_id == runtime_id),
            )
            .map(|(drag, target)| {
                format!(
                    "sidebar-workspace-reorder-{}-{}-{}-{}-{}",
                    runtime_id, drag.project_id, drag.workspace_id, target.after, workspace_id
                )
            });
        let workspace_hover_key =
            motion::hover_key("sidebar-workspace", rt.scoped_hover_target(&workspace_id));
        let workspace_row_selector = rt.debug_selector("sidebar-workspace-row", &workspace_id);
        let row =
            div()
                .id(rt.scoped_raw_id(format!("sidebar-workspace-row-{workspace_id}")))
                .debug_selector(move || workspace_row_selector.clone())
                .group(hover_group.clone())
                .relative()
                .w_full()
                .min_w_0()
                .min_h(px(44.0))
                .cursor_pointer()
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .rounded(px(8.0))
                .on_hover(motion::hover_track_row_listener(
                    cx.entity_id(),
                    SIDEBAR_SESSION_LIST_HOVER_TRACK,
                    workspace_hover_key.clone(),
                    false,
                ))
                .on_prepaint(motion::hover_track_row_prepaint(
                    SIDEBAR_SESSION_LIST_HOVER_TRACK,
                    workspace_hover_key,
                    8.0,
                    false,
                ))
                .when(collapsed, |this| {
                    this.border_1().border_color(cx.theme().transparent)
                })
                .tooltip(move |window, cx| Tooltip::new(tooltip_branch.clone()).build(window, cx))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if is_focal {
                        this.activate_and_toggle_sidebar_workspace(workspace_for_click.clone(), cx)
                    } else {
                        this.activate_and_toggle_sidebar_workspace_for_runtime(
                            &click_rt_id,
                            workspace_for_click.clone(),
                            cx,
                        )
                    }
                }))
                .when_some(workspace_drop_after, |this, after| {
                    this.child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .h(px(2.0))
                            .bg(cx.theme().drag_border)
                            .map(|line| if after { line.bottom_0() } else { line.top_0() }),
                    )
                })
                .when(reorder_enabled && editable, |this| {
                    this.on_mouse_up(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.finish_sidebar_workspace_drag(
                                &release_out_workspace_project_id,
                                &release_out_workspace_id,
                                cx,
                            );
                        }),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.finish_sidebar_workspace_drag(
                                &release_workspace_project_id,
                                &release_workspace_id,
                                cx,
                            );
                        }),
                    )
                    .on_drag(workspace_drag_payload, move |drag, cursor_offset, _, cx| {
                        cx.stop_propagation();
                        let _ = workspace_drag_entity.update(cx, |this, cx| {
                            this.start_sidebar_workspace_drag(drag, f32::from(cursor_offset.y), cx);
                        });
                        cx.new(|_| drag.clone())
                    })
                    .on_drag_move(cx.listener(
                        move |this, event: &DragMoveEvent<SidebarWorkspaceDrag>, _, cx| {
                            let position = event.event.position;
                            let inside_target = position.x
                                >= event.bounds.left() - px(SIDEBAR_DRAG_HORIZONTAL_SLOP)
                                && position.x
                                    <= event.bounds.right() + px(SIDEBAR_DRAG_HORIZONTAL_SLOP)
                                && position.y
                                    >= event.bounds.top() - px(SIDEBAR_WORKSPACE_REORDER_GAP / 2.0)
                                && position.y
                                    <= event.bounds.bottom()
                                        + px(SIDEBAR_WORKSPACE_REORDER_GAP / 2.0);
                            if !inside_target {
                                return;
                            }
                            let drag = event.drag(cx).clone();
                            if drag.source_runtime_id == workspace_drag_target_rt_id
                                && drag.project_id == workspace_drag_target_project_id
                                && drag.workspace_id != workspace_drag_target_id
                            {
                                cx.stop_propagation();
                                this.preview_sidebar_workspace_reorder(
                                    &drag,
                                    &workspace_drag_target_id,
                                    position.y >= event.bounds.center().y,
                                    cx,
                                );
                            }
                        },
                    ))
                })
                .on_drop(cx.listener(|this, drag: &SidebarWorkspaceDrag, _, cx| {
                    this.finish_sidebar_workspace_drag(&drag.project_id, &drag.workspace_id, cx);
                    cx.stop_propagation();
                }))
                .child(
                    h_flex()
                        // The menu hangs off the row's content, not off the row
                        // itself, so the row's right-click guard stops fall-through
                        // to the sidebar root menu without swallowing this trigger.
                        .id(rt.scoped_raw_id(format!("sidebar-workspace-content-{workspace_id}")))
                        .context_menu(move |menu, window, cx| {
                            Self::build_sidebar_workspace_menu(
                                menu,
                                workspace_menu_rt_id.clone(),
                                is_focal,
                                editable,
                                workspace_menu_project_id.clone(),
                                workspace_menu_workspace_id.clone(),
                                workspace_menu_branch.clone(),
                                workspace_menu_entity.clone(),
                                window,
                                cx,
                            )
                        })
                        .min_h(px(44.0))
                        .w_full()
                        .min_w_0()
                        .items_center()
                        .gap(px(SIDEBAR_ICON_TITLE_GAP))
                        .pl_0()
                        .pr(px(if !editable {
                            8.0
                        } else if managed_worktree && is_focal {
                            106.0
                        } else {
                            34.0
                        }))
                        .child(
                            h_flex()
                                .w(px(SIDEBAR_PROJECT_ICON_SLOT_SIZE))
                                .h(px(SIDEBAR_PROJECT_ICON_SLOT_SIZE))
                                .flex_none()
                                .items_start()
                                .justify_center()
                                .pt(px(SIDEBAR_WORKSPACE_STATUS_TOP_OFFSET))
                                .child(status_indicator),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap(px(0.0))
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_base()
                                        .font_semibold()
                                        .text_color(workspace_title_color)
                                        .group_hover(&hover_group, |style| {
                                            style.text_color(cx.theme().sidebar_foreground)
                                        })
                                        .child(workspace_title),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .text_xs()
                                        .text_color(cx.theme().sidebar_foreground.opacity(0.48))
                                        .truncate()
                                        .child(branch),
                                ),
                        ),
                )
                .when(editable, |this| {
                    this.child(
                        h_flex()
                            .id(rt
                                .scoped_raw_id(format!("sidebar-workspace-actions-{workspace_id}")))
                            .absolute()
                            .right_1()
                            .top(px(8.0))
                            .h(px(24.0))
                            .items_center()
                            .invisible()
                            .group_hover(&hover_group, |style| style.visible())
                            .child({
                                let new_hover_key = rt.scoped_raw_id(format!(
                                    "sidebar-row-icon:workspace-new-{workspace_id}"
                                ));
                                crate::animated_icon::hover_icon_wrapper(
                                    new_hover_key.clone(),
                                    cx.entity_id(),
                                    Button::new(rt.scoped_raw_id(format!(
                                        "sidebar-workspace-new-{workspace_id}"
                                    )))
                                    .xsmall()
                                    .with_variant(sidebar_ghost_variant(cx))
                                    .compact()
                                    .w(px(24.0))
                                    .h(px(24.0))
                                    .p(px(0.0))
                                    .child(
                                        crate::animated_icon::AnimatedIcon::for_hover_key(
                                            crate::animated_icon::AnimatedIconKind::Plus,
                                            new_hover_key.as_ref(),
                                        )
                                        .size(px(12.0)),
                                    )
                                    .tooltip(locale::text(
                                        "New Session in this Workspace",
                                        "在此工作区新建会话",
                                        "在此工作區新增工作階段",
                                    ))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        if is_focal {
                                            this.open_new_session(
                                                Some(NewSessionOpenTarget::Workspace(
                                                    workspace_for_new.clone(),
                                                )),
                                                window,
                                                cx,
                                            );
                                        } else {
                                            this.open_new_session_on_runtime_project(
                                                new_session_rt_id.clone(),
                                                new_session_project_id.clone(),
                                                window,
                                                cx,
                                            );
                                        }
                                    })),
                                )
                            })
                            .when(managed_worktree && is_focal, |this| {
                                this.child(
                                    Button::new(rt.scoped_raw_id(format!(
                                        "sidebar-workspace-edit-{workspace_id}"
                                    )))
                                    .xsmall()
                                    .with_variant(sidebar_ghost_variant(cx))
                                    .compact()
                                    .w(px(24.0))
                                    .h(px(24.0))
                                    .icon(sidebar_icon("icons/vibex/pencil.svg"))
                                    .tooltip(locale::text(
                                        "Rename Worktree",
                                        "重命名 Worktree",
                                        "重新命名 Worktree",
                                    ))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.confirm_rename_sidebar_worktree(
                                            workspace_edit_id.clone(),
                                            workspace_edit_title.clone(),
                                            workspace_edit_branch.clone(),
                                            window,
                                            cx,
                                        );
                                    })),
                                )
                                .child(
                                    Button::new(rt.scoped_raw_id(format!(
                                        "sidebar-workspace-delete-{workspace_id}"
                                    )))
                                    .xsmall()
                                    .with_variant(sidebar_ghost_variant(cx))
                                    .compact()
                                    .w(px(24.0))
                                    .h(px(24.0))
                                    .icon(sidebar_icon("icons/vibex/trash-2.svg"))
                                    .tooltip(locale::text(
                                        "Delete Worktree",
                                        "删除 Worktree",
                                        "刪除 Worktree",
                                    ))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.confirm_delete_sidebar_worktree(
                                            workspace_delete.clone(),
                                            workspace_delete_title.clone(),
                                            window,
                                            cx,
                                        );
                                    })),
                                )
                            }),
                    )
                });

        if collapsed {
            if workspace_reorder_offset.is_none() || workspace_reorder_animation_id.is_none() {
                return row.left(px(workspace_offset)).into_any_element();
            }
            let workspace = row.left(px(workspace_offset));
            return if let (Some(offset), Some(animation_id)) =
                (workspace_reorder_offset, workspace_reorder_animation_id)
            {
                Transition::new(SIDEBAR_REORDER_TRANSITION_DURATION)
                    .ease(motion::EASE_RESORT.easing())
                    .slide_y(offset, px(0.0))
                    .apply(workspace, animation_id)
                    .into_any_element()
            } else {
                workspace.into_any_element()
            };
        }

        let mut sessions = self.render_sidebar_workspace_children(
            rt,
            groups,
            project_index,
            workspace_index,
            None,
            reorder_enabled,
            strings,
            0,
            cx,
        );
        if sessions.is_empty() {
            sessions.push(sidebar_empty_sessions(strings, cx));
        }
        let workspace = v_flex()
            .id(rt.scoped_raw_id(format!("sidebar-workspace-{workspace_id}")))
            .relative()
            .left(px(workspace_offset))
            .w_full()
            .min_w_0()
            .gap(px(5.0))
            .overflow_x_hidden()
            .rounded(px(10.0))
            .border_1()
            .border_color(card_border_color)
            .pr(px(4.0))
            .pb(px(4.0))
            .child(row)
            .child(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap(px(SIDEBAR_SESSION_CONTENT_GAP))
                    .pl(px(
                        SIDEBAR_WORKSPACE_SESSION_INDENT - SIDEBAR_WORKSPACE_SESSION_CARD_OVERHANG
                    ))
                    .children(sessions),
            );
        if let (Some(offset), Some(animation_id)) =
            (workspace_reorder_offset, workspace_reorder_animation_id)
        {
            Transition::new(SIDEBAR_REORDER_TRANSITION_DURATION)
                .ease(motion::EASE_RESORT.easing())
                .slide_y(offset, px(0.0))
                .apply(workspace, animation_id)
                .into_any_element()
        } else {
            workspace.into_any_element()
        }
    }

    /// The project session currently visible in the main conversation viewport.
    ///
    /// Returns `None` while the workbench is in Bots mode, showing a secondary
    /// tab (`management` / `usage`), or composing a new session, so project
    /// replies arriving while the reader is elsewhere still increment the
    /// `Projects` tab unread badge.
    pub(super) fn actively_viewed_project_session_id(&self) -> Option<&VibexSessionId> {
        if self.bot_shell.bot_mode
            || self.ui_state.workbench.active_tab != "agent"
            || self.new_session_open
        {
            return None;
        }
        let session_id = self.selected_session_id.as_ref()?;
        (!self.is_bot_session(session_id)).then_some(session_id)
    }

    pub(super) fn mark_project_session_read(&mut self, session_id: &VibexSessionId) -> bool {
        mark_agent_session_read(
            &mut self.unread_agent_completion_session_ids,
            &mut self.unread_agent_message_counts,
            session_id,
        )
    }

    pub(in crate::app) fn mark_project_session_read_and_sync(
        &mut self,
        session_id: &VibexSessionId,
        cx: &mut Context<Self>,
    ) -> bool {
        let local_changed = self.mark_project_session_read(session_id);
        let Some(runtime_id) = self.active_remote_runtime_id() else {
            return local_changed;
        };
        let mirror_had_unread = self
            .sidebar_mirrors
            .get(&runtime_id)
            .and_then(|mirror| mirror.organization.as_ref())
            .is_some_and(|org| {
                org.unread_session_ids
                    .iter()
                    .any(|id| id == session_id.as_str())
            });
        if local_changed || mirror_had_unread {
            self.sync_remote_sessions_unread(vec![session_id.as_str().to_string()], false, cx);
            return true;
        }
        false
    }

    pub(in crate::app) fn collect_unsynced_remote_unread_additions(
        &self,
        previous: &BTreeSet<String>,
    ) -> Vec<String> {
        let Some(runtime_id) = self.active_remote_runtime_id() else {
            return Vec::new();
        };
        let mirrored_unread: std::collections::HashSet<&str> = self
            .sidebar_mirrors
            .get(&runtime_id)
            .and_then(|mirror| mirror.organization.as_ref())
            .map(|org| org.unread_session_ids.iter().map(String::as_str).collect())
            .unwrap_or_default();
        self.unread_agent_completion_session_ids
            .iter()
            .filter(|session_id| {
                !previous.contains(*session_id) && !mirrored_unread.contains(session_id.as_str())
            })
            .cloned()
            .collect()
    }

    /// Total unseen final replies across non-Bot project sessions, backing the
    /// `Projects` sidebar mode tab unread pill.
    ///
    /// - Single scope: active runtime's project unread count.
    /// - Multi-instance `Tabs` view: only the currently selected instance tab's
    ///   project unread count (unselected tabs carry their own unread pill).
    /// - Multi-instance `Grouped` view: aggregated across all visible runtimes.
    pub(super) fn projects_unread_count(&self) -> usize {
        let active_id = self.runtime_registry.active_runtime_id();
        let scope = &self.ui_state.sidebar.runtime_scope;
        if self.runtime_registry.runtimes.is_empty() || !scope.is_aggregated() {
            return self.projects_unread_count_for_runtime(active_id);
        }
        if let Some(selected_rt) = self.selected_sidebar_instance_tab_runtime_id() {
            return self.projects_unread_count_for_runtime(&selected_rt);
        }

        let online_only = matches!(scope, SidebarRuntimeScope::Online);
        let mut total = self.projects_unread_count_for_runtime(active_id);

        if active_id != LOCAL_RUNTIME_ID {
            total += self.projects_unread_count_for_runtime(LOCAL_RUNTIME_ID);
        }
        for rt in &self.runtime_registry.runtimes {
            if rt.id == active_id {
                continue;
            }
            if online_only
                && !self.runtime_pool.has_online_client(&rt.id)
                && !self
                    .remote_client
                    .as_ref()
                    .is_some_and(|client| client.runtime_id == rt.id)
            {
                continue;
            }
            total += self.projects_unread_count_for_runtime(&rt.id);
        }

        total
    }

    /// Unseen final replies across non-Bot project sessions for a single
    /// runtime instance, excluding sessions actively running, waiting, or
    /// failed.
    pub(in crate::app) fn projects_unread_count_for_runtime(&self, rt_id: &str) -> usize {
        let active_id = self.runtime_registry.active_runtime_id();
        let count_mirror_unread = |target_id: &str, exclude_session_id: Option<&str>| -> usize {
            let Some(mirror) = self.sidebar_mirrors.get(target_id) else {
                return 0;
            };
            let Some(org) = mirror.organization.as_ref() else {
                return 0;
            };
            if org.unread_session_ids.is_empty() {
                return 0;
            }
            let unread_ids: std::collections::HashSet<&str> =
                org.unread_session_ids.iter().map(String::as_str).collect();
            mirror
                .sessions
                .iter()
                .filter(|session| {
                    exclude_session_id != Some(session.id.as_str())
                        && session.is_visible_on_sidebar()
                        && unread_ids.contains(session.id.as_str())
                        && !session_display_state_suppresses_unread(parse_mirrored_session_state(
                            &session.state,
                            session.is_running,
                            session.needs_attention,
                        ))
                })
                .count()
        };

        if rt_id != active_id {
            return count_mirror_unread(rt_id, None);
        }

        if !self.sessions_loaded && self.unread_agent_completion_session_ids.is_empty() {
            let pending_focus = self
                .pending_scoped_session_focus
                .as_ref()
                .filter(|(pending_rt, _)| pending_rt == active_id)
                .map(|(_, session_id)| session_id.as_str());
            count_mirror_unread(active_id, pending_focus)
        } else {
            self.unread_agent_completion_session_ids
                .iter()
                .filter(|session_id| {
                    let Ok(id) = VibexSessionId::parse(session_id.as_str()) else {
                        return true;
                    };
                    if self.is_bot_session(&id) {
                        return false;
                    }
                    if let Some(session) = self.registered_session(id.as_str()) {
                        return session_belongs_on_sidebar(session)
                            && !session_display_state_suppresses_unread(
                                self.sidebar_session_row_state(session),
                            );
                    }
                    true
                })
                .map(|session_id| {
                    self.unread_agent_message_counts
                        .get(session_id)
                        .copied()
                        .unwrap_or(1)
                        .max(1)
                })
                .sum()
        }
    }

    /// Raises the unread mark for terminal turns that ended unseen.
    ///
    /// An ACP session's completion is a timeline item, which the live stream
    /// delivers and [`update_unread_agent_completions`] reads. A terminal
    /// session has no transcript Vibex can see: its completion is the agent
    /// CLI's own report, folded into `completed_at_ms` when the activity left
    /// `Working`. Without this the row for a CLI that finished while the reader
    /// was elsewhere stayed plain — the one state the mark exists for.
    ///
    /// The same watermark protects both: a completion the reader was watching
    /// when it happened must not raise a dot when the next snapshot replays it.
    /// Returns whether a mark was raised. The caller decides what to do with
    /// [`Self::unread_agent_completion_session_ids`]; the sidebar projection is
    /// invalidated by the snapshot upsert and by the unknown-row branch.
    pub(in crate::app) fn mark_terminal_completions_unread(
        &mut self,
        sessions: &[AgentSession],
    ) -> bool {
        let selected = self.actively_viewed_project_session_id().cloned();
        let mut changed = false;
        for session in sessions {
            if self.is_bot_session_record(session) {
                continue;
            }
            let Some(completed_at_ms) = session
                .terminal
                .as_deref()
                .filter(|_| session.is_terminal())
                .and_then(|facts| facts.completed_at_ms)
            else {
                continue;
            };
            if completed_at_ms <= 0 {
                continue;
            }
            let session_id = session.id.as_str().to_string();
            let watermark = self
                .unread_completion_watermarks
                .get(&session_id)
                .copied()
                .unwrap_or_default();
            if completed_at_ms <= watermark {
                continue;
            }
            self.unread_completion_watermarks
                .insert(session_id.clone(), completed_at_ms);
            // The reader was looking at the turn as it ended, so it is not
            // unread; the watermark still advances, which is what keeps the
            // next snapshot from raising it. Also skip raising unread if the
            // session has already moved into an active running/waiting/error state.
            if selected.as_ref() == Some(&session.id)
                || session_display_state_suppresses_unread(session.display_state())
            {
                continue;
            }
            self.unread_agent_completion_session_ids
                .insert(session_id.clone());
            let entry = self
                .unread_agent_message_counts
                .entry(session_id)
                .or_insert(0);
            *entry = entry.saturating_add(1);
            changed = true;
        }
        changed
    }

    /// The state one sidebar row reports for a session.
    ///
    /// Every row that lists a session answers the same question — is this
    /// session working, parked on the user, or settled — so the navigation rows
    /// and the delegated child rows below them resolve it here instead of each
    /// keeping a projection of its own. An unanswered approval or input request
    /// outranks both the optimistic local dispatch and the still-open provider
    /// turn: the Agent is parked on the user, so the row asks for the answer
    /// instead of spinning.
    ///
    /// The request index is a live-stream projection and can outlive its card —
    /// an interrupt cancels the native callback without recording a resolution
    /// — so it only takes the mark while the session can still be parked on it.
    /// Once the session settles, fails, or closes, the persisted state wins and
    /// the row stops asking about a request that has no surface left.
    pub(in crate::app) fn sidebar_session_row_state(
        &self,
        session: &AgentSession,
    ) -> AgentSessionState {
        // The shared projection answers for both transports: an ACP session
        // reports its lifecycle, a terminal session reports what its Agent was
        // last observed doing. Reading `session.state` here was what left every
        // native-terminal row looking idle: its persisted state only ever says
        // whether the session is open, so the working pulse and the attention
        // glyph never had a state to come from.
        let state = session.display_state();
        if session_awaits_user_input(state, &self.pending_user_request_ids, session.id.as_str()) {
            AgentSessionState::NeedsInput
        } else {
            sidebar_session_display_state(state, self.session_turn_pending(&session.id))
        }
    }

    /// The hour a row reports for a queued send, when its state can still send.
    ///
    /// A pending scheduled send is the row's posture for as long as it waits. A
    /// session created for such a send reports `Initializing` until the message
    /// is actually submitted, and that transient state must not take the mark:
    /// the row is waiting on the clock, not on a runtime. The states that can
    /// still send take the mark; a running turn, an Agent parked on the user, or
    /// a closed session keeps its own.
    pub(in crate::app) fn scheduled_message_at_for_row(
        &self,
        rt: Option<&SidebarRuntimeRenderContext>,
        session_id: &VibexSessionId,
        display_state: AgentSessionState,
    ) -> Option<i64> {
        matches!(
            display_state,
            AgentSessionState::Initializing | AgentSessionState::Idle | AgentSessionState::Error
        )
        .then(|| match rt {
            Some(rt) if !rt.is_focal => rt.next_scheduled_message_at(session_id.as_str()),
            _ => self.next_scheduled_message_at(session_id),
        })
        .flatten()
    }

    /// The status column one session row paints.
    ///
    /// One builder for every row that lists a session, so a mark, a label, a
    /// time and a pin cannot mean one thing on a navigation row and another one
    /// level down.
    pub(in crate::app) fn render_sidebar_status_column(
        &self,
        status: SidebarSessionStatusColumn,
        cx: &App,
    ) -> AnyElement {
        let SidebarSessionStatusColumn {
            prefix,
            runtime_id,
            is_focal,
            session_id,
            display_state,
            auto_continue_enabled,
            auto_continue_paused,
            last_message_at_ms,
            scheduled_at_ms,
            has_unread_completion,
            pinned,
            hover_group,
        } = status;
        let id_key = match runtime_id.as_deref() {
            Some(rt_id) => format!("{rt_id}:{session_id}"),
            None => session_id.clone(),
        };
        let status_selector = if is_focal {
            format!("{prefix}-status-{session_id}")
        } else {
            format!(
                "{prefix}-status-{}-{session_id}",
                runtime_id.as_deref().unwrap_or("remote")
            )
        };
        let strings = self.strings();
        // The attention glyph answers the user, so it outranks the optimistic
        // local dispatch, the still-open provider turn and the row's own label.
        let awaiting_user = display_state == AgentSessionState::NeedsInput;
        let generating = display_state == AgentSessionState::Running;
        let has_error = display_state == AgentSessionState::Error;
        let has_unread_completion = has_unread_completion
            && !awaiting_user
            && !generating
            && display_state != AgentSessionState::Initializing
            && !has_error;
        let state_label = if scheduled_at_ms.is_some() {
            None
        } else {
            (display_state != AgentSessionState::Error)
                .then(|| sidebar_session_state_label(display_state, strings))
                .flatten()
        };
        // The compact mark every row shows for the session's own state: a light
        // pulse while the Agent works, the attention glyph while it is parked on
        // the user, a dot for the states a dot can carry — and nothing at all
        // once it has settled. A pinned row keeps it too, drawn in the lane left
        // of the pin mark, so pinning a session never hides whether it is still
        // working.
        //
        // A queued send outranks that mark: the session is already waiting on
        // the clock, and its countdown stands where the state's mark would.
        let status_mark = if let Some(at_ms) = scheduled_at_ms {
            Some(self.render_scheduled_session_indicator(id_key.as_str(), at_ms, cx))
        } else {
            // One gate answers for both transports. A terminal session's state
            // is already its Agent's observed activity — [`AgentSession::display_state`]
            // folded it in before the row was built — so the working pulse, the
            // attention glyph and the settled row all come from here. `Unknown`
            // keeps the lifecycle state, which is the honest answer for a
            // terminal whose observation has not landed.
            sidebar_session_state_mark(
                prefix,
                id_key.as_str(),
                display_state,
                auto_continue_enabled,
                has_unread_completion,
                strings.sidebar_needs_input,
                cx,
            )
        };
        // A row that is waiting for a send reads as the time left to wait; the
        // absolute deadline stays in the indicator's own tooltip, where there is
        // room to say both.
        let time_label = match scheduled_at_ms {
            Some(at_ms) => message_schedule::format_schedule_countdown(
                at_ms.saturating_sub(unix_timestamp_ms()),
            ),
            None => {
                format_sidebar_session_time(last_message_at_ms, self.resolved_locale(), strings)
            }
        };
        let auto_continue_paused_label =
            locale::text("Auto continue paused", "自动继续已暂停", "自動繼續已暫停");
        let batch_active_here = self.sidebar_batch_mode
            && match runtime_id.as_deref() {
                Some(rt_id) => {
                    self.sidebar_batch_runtime_matches(rt_id)
                        && self.sidebar_runtime_is_editable(rt_id)
                }
                None => is_focal,
            };
        h_flex()
            .debug_selector(move || status_selector.clone())
            .w(px(SIDEBAR_STATUS_COLUMN_WIDTH))
            .flex_none()
            .items_center()
            .justify_end()
            .gap(px(6.0))
            .text_sm()
            .text_color(cx.theme().sidebar_foreground.opacity(0.48))
            // The hover action cluster paints over this exact column, so the
            // whole column yields to it in every row that owns one. A pinned
            // row yields too: the cluster's own pin button carries the pinned
            // mark in the warning color while the pointer is on the row.
            .when_some(
                hover_group.filter(|_| !batch_active_here),
                |this, hover_group| this.group_hover(&hover_group, |style| style.invisible()),
            )
            .when(auto_continue_paused, |this| {
                this.child(
                    div()
                        .id(format!("{prefix}-auto-continue-paused-{id_key}"))
                        .flex_none()
                        .tooltip(move |window, cx| {
                            Tooltip::new(auto_continue_paused_label).build(window, cx)
                        })
                        .child(
                            sidebar_icon("icons/vibex/pause.svg")
                                .size(px(14.0))
                                .text_color(cx.theme().muted_foreground),
                        ),
                )
            })
            .when_some(status_mark, |this, mark| this.child(mark))
            .when(!pinned && !awaiting_user && !generating, |this| {
                this.when_some(state_label, |this, label| {
                    this.child(
                        div()
                            .h(px(16.0))
                            .flex_none()
                            .rounded(px(4.0))
                            .px(px(6.0))
                            .text_xs()
                            .bg(cx.theme().secondary)
                            .text_color(cx.theme().muted_foreground)
                            .child(label),
                    )
                })
                .when(
                    state_label.is_none()
                        && !has_unread_completion
                        && !has_error
                        && !auto_continue_paused
                        && (scheduled_at_ms.is_some()
                            || self.ui_state.sidebar.show_session_activity_time),
                    |this| this.child(time_label),
                )
            })
            .when(has_unread_completion, |this| {
                this.child(
                    div()
                        .id(format!("{prefix}-unread-{id_key}"))
                        .size(px(7.0))
                        .flex_none()
                        .rounded_full()
                        .bg(cx.theme().primary),
                )
            })
            .when(has_error, |this| {
                this.child(sidebar_status_dot(cx.theme().danger))
            })
            // The pin mark owns the column's trailing slot, so a pinned session
            // reports its state to the mark's left instead of losing it to the
            // pin.
            .when(pinned, |this| {
                this.child(
                    sidebar_icon("icons/vibex/pin.svg")
                        .size(px(14.0))
                        .text_color(cx.theme().warning),
                )
            })
            .into_any_element()
    }

    /// Green icons rendered right after a session's title while that session is
    /// actively driving the embedded browser, computer control, or phone control.
    pub(in crate::app) fn render_sidebar_active_control_marks(
        &self,
        session_id: &str,
        prefix: &str,
        cx: &App,
    ) -> Option<AnyElement> {
        let tools = self.session_active_control_tools(session_id);
        if tools.is_empty() {
            return None;
        }
        Some(
            h_flex()
                .id(format!("{prefix}-active-controls-{session_id}"))
                .flex_none()
                .items_center()
                .gap(px(3.0))
                .children(tools.into_iter().map(|tool| {
                    let slug = sidebar_active_control_slug(tool);
                    let tip = sidebar_active_control_tooltip(tool);
                    div()
                        .id(format!("{prefix}-active-control-{slug}-{session_id}"))
                        .flex_none()
                        .flex()
                        .items_center()
                        .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
                        .child(
                            Icon::default()
                                .path(sidebar_active_control_icon_path(tool))
                                .size(px(12.0))
                                .text_color(cx.theme().success),
                        )
                }))
                .into_any_element(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn render_sidebar_session(
        &mut self,
        rt: &Rc<SidebarRuntimeRenderContext>,
        session: &AgentSession,
        project_scope_id: &str,
        reorder_enabled: bool,
        show_worktree_identity: bool,
        group_id: Option<&str>,
        strings: &'static Strings,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_focal = rt.is_focal;
        let session_id_string = session.id.as_str().to_string();
        let session_item = SidebarOrganizationItem::Session(session_id_string.clone());
        // A row that moves with the selection is painted like one, so the wash
        // the user sees is exactly the set a drag carries.
        let move_selected = is_focal && self.sidebar_row_is_move_selected(&session_item);
        // A member row is painted by its group, so the drag it starts carries
        // the rows of that group rather than the project band behind it.
        let drag_session_ids = if is_focal {
            match group_id {
                Some(group_id) => {
                    self.sidebar_group_drag_session_ids(group_id, session_id_string.as_str())
                }
                None => self
                    .sidebar_drag_items(&session_item)
                    .into_iter()
                    .filter_map(|item| match item {
                        SidebarOrganizationItem::Session(id) => Some(id),
                        _ => None,
                    })
                    .collect::<Vec<_>>(),
            }
        } else {
            vec![session_id_string.clone()]
        };
        // A right click inside a shift/ctrl selection makes the whole selection
        // the target of every command the menu offers; a right click on a row
        // outside it keeps the per-session menu, so a batch command never
        // appears for a selection the user cannot see.
        let batch_selection = if is_focal {
            self.sidebar_batch_selection(&session_item)
        } else {
            None
        };
        // The selection is the same set the drag gesture carries, so the group
        // item names the rows the menu would put in one group — when they share
        // a Worktree, because a group only holds one.
        let selection_group_creation = if is_focal {
            self.sidebar_move_group_creation_candidates()
        } else {
            None
        };
        self.build_sidebar_session_element(
            cx.weak_entity(),
            cx.entity_id(),
            rt,
            session,
            project_scope_id,
            reorder_enabled,
            show_worktree_identity,
            group_id,
            strings,
            move_selected,
            drag_session_ids,
            batch_selection,
            selection_group_creation,
            cx,
        )
    }

    /// Read-only twin of [`Self::render_sidebar_session`] used by
    /// [`SidebarSessionRun`] during prepaint so scrolling and building visible
    /// rows never calls `Entity::update` on the workbench.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn build_sidebar_session_read(
        &self,
        workbench: WeakEntity<Self>,
        workbench_id: EntityId,
        rt: &Rc<SidebarRuntimeRenderContext>,
        session: &AgentSession,
        groups: &[SidebarProjectProjection],
        project_scope_id: &str,
        reorder_enabled: bool,
        show_worktree_identity: bool,
        group_id: Option<&str>,
        strings: &'static Strings,
        cx: &App,
    ) -> AnyElement {
        let is_focal = rt.is_focal;
        let session_id_string = session.id.as_str().to_string();
        let session_item = SidebarOrganizationItem::Session(session_id_string.clone());
        let move_selected = is_focal && self.sidebar_row_is_move_selected(&session_item);
        let drag_session_ids = if is_focal {
            match group_id {
                Some(group_id) => {
                    self.sidebar_group_drag_session_ids(group_id, session_id_string.as_str())
                }
                None => self
                    .sidebar_drag_items_read(&session_item, groups)
                    .into_iter()
                    .filter_map(|item| match item {
                        SidebarOrganizationItem::Session(id) => Some(id),
                        _ => None,
                    })
                    .collect::<Vec<_>>(),
            }
        } else {
            vec![session_id_string.clone()]
        };
        let batch_selection = if is_focal {
            self.sidebar_batch_selection_read(&session_item, groups)
        } else {
            None
        };
        let selection_group_creation = if is_focal {
            self.sidebar_move_group_creation_candidates_read()
        } else {
            None
        };
        self.build_sidebar_session_element(
            workbench,
            workbench_id,
            rt,
            session,
            project_scope_id,
            reorder_enabled,
            show_worktree_identity,
            group_id,
            strings,
            move_selected,
            drag_session_ids,
            batch_selection,
            selection_group_creation,
            cx,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn build_sidebar_session_element(
        &self,
        workbench: WeakEntity<Self>,
        workbench_id: EntityId,
        rt: &Rc<SidebarRuntimeRenderContext>,
        session: &AgentSession,
        project_scope_id: &str,
        reorder_enabled: bool,
        show_worktree_identity: bool,
        group_id: Option<&str>,
        strings: &'static Strings,
        move_selected: bool,
        drag_session_ids: Vec<String>,
        batch_selection: Option<Rc<SidebarSelectionSlice>>,
        selection_group_creation: Option<(String, String, Vec<String>)>,
        cx: &App,
    ) -> AnyElement {
        let is_focal = rt.is_focal;
        let editable = rt.editable;
        let runtime_id = rt.runtime_id.clone();
        let batch_mode = self.sidebar_row_shows_batch_checkbox(&runtime_id, editable);
        let project_scope_id = project_scope_id.to_string();
        let selected = is_focal && self.selected_session_id.as_ref() == Some(&session.id);
        let pinned = rt.org_view.pinned_session_ids.contains(session.id.as_str());
        let batch_selected = batch_mode
            && self.sidebar_batch_runtime_matches(&runtime_id)
            && self
                .sidebar_state
                .selected_ids
                .contains(session.id.as_str());
        let renaming = self.sidebar_rename_runtime_matches(&runtime_id)
            && self.sidebar_rename_target == Some(SidebarRenameTarget::Session(session.id.clone()));
        let session_id_string = session.id.as_str().to_string();
        let branch_collapsed = is_focal && self.delegated_branch_is_collapsed(&session_id_string);
        // The line under the title reports what the branch is holding back, so
        // it stays while the rows it counts are off screen. Selecting the row
        // asks for the branch's page; a request that has not answered has
        // revealed nothing, and the line must not leave with it.
        let branch_summary = if is_focal {
            self.delegated_tree
                .get(&session_id_string)
                .filter(|_| self.delegated_branch_hides_descendants(&session_id_string))
                .and_then(|node| {
                    sidebar_hidden_branch_summary(
                        self.resolved_locale(),
                        node.active_descendants,
                        node.blocked_descendants,
                    )
                })
        } else {
            None
        };
        let row_focus = is_focal.then(|| {
            self.delegated_row_focus
                .borrow_mut()
                .entry(session_id_string.clone())
                .or_insert_with(|| cx.focus_handle())
                .clone()
        });
        let key_session_id = session_id_string.clone();
        let display_state = if is_focal {
            self.sidebar_session_row_state(session)
        } else {
            session.display_state()
        };
        let session_item = SidebarOrganizationItem::Session(session_id_string.clone());
        let worktree_tooltip = (show_worktree_identity
            && session.workspace_mode == WorkspaceMode::VibexWorktree)
            .then(|| {
                if is_focal {
                    let context = self.workspace_contexts.get(session.workspace_id.as_str());
                    let branch = context
                        .and_then(|context| context.branch.as_deref())
                        .unwrap_or("unknown");
                    let lifecycle_state =
                        context.and_then(|context| context.worktree_lifecycle_state);
                    let tooltip = lifecycle_state.map_or_else(
                        || format!("Worktree · {branch}"),
                        |state| {
                            format!(
                                "Worktree · {branch} · {}",
                                sidebar_worktree_lifecycle_label(state)
                            )
                        },
                    );
                    (tooltip, lifecycle_state)
                } else {
                    let branch = rt
                        .org_view
                        .worktree_titles
                        .get(session.workspace_id.as_str())
                        .map(String::as_str)
                        .unwrap_or("worktree");
                    let lifecycle_state = rt
                        .org_view
                        .worktree_lifecycle
                        .get(session.workspace_id.as_str())
                        .copied();
                    let tooltip = lifecycle_state.map_or_else(
                        || format!("Worktree · {branch}"),
                        |state| {
                            format!(
                                "Worktree · {branch} · {}",
                                sidebar_worktree_lifecycle_label(state)
                            )
                        },
                    );
                    (tooltip, lifecycle_state)
                }
            });
        let sidebar_agent_id = if is_focal {
            let selected_runtime = selected.then(|| self.selected_runtime_selection());
            let selected_desired_agent_id = selected_runtime
                .as_ref()
                .and_then(|selection| selection.as_ref().map(|selection| &selection.agent_id));
            let cached_desired_agent_id = self.session_desired_agent_id(&session_id_string);
            sidebar_session_agent_id(
                &session.agent_id,
                selected_desired_agent_id,
                cached_desired_agent_id,
            )
        } else {
            session.agent_id.clone()
        };
        let hover_group: SharedString = rt.scoped_id("sidebar-session", &session_id_string);
        // The branch toggle owns the row's trailing edge and is painted only
        // while the pointer is on the row: the left edge belongs to the Agent
        // logo, and the slot it keeps keeps the title from reflowing on hover.
        let disclosure = if is_focal {
            self.delegated_toggle_slot_read(workbench.clone(), &session_id_string, &hover_group, cx)
        } else {
            None
        };
        let context_menu_hovered = self.sidebar_context_menu_runtime_matches(&runtime_id)
            && self.sidebar_context_menu_target
                == Some(SidebarContextMenuTarget::Session(session_id_string.clone()));
        // The menu offers the click path for group membership, so joining and
        // leaving do not depend on discovering the drag gesture.
        // "Open in split" puts this row beside the session being read, so it
        // needs one to split beside, that session must not be this row, and a
        // split in front must have room for another pane.
        let open_in_split_available = is_focal
            && self.open_in_split_availability(&session_id_string)
                == OpenInSplitAvailability::Available;
        let session_group_membership = rt
            .org_view
            .organization
            .group_of_session(&session_id_string)
            .map(str::to_string);
        let session_group_candidates = if session_group_membership.is_some() {
            Vec::new()
        } else {
            rt.group_ids_for_workspace(session.project_id.as_str(), session.workspace_id.as_str())
                .into_iter()
                .filter_map(|group_id| {
                    rt.org_view
                        .organization
                        .group(&group_id)
                        .map(|group| (group_id, group.name.clone()))
                })
                .collect::<Vec<_>>()
        };
        let resolved_locale = self.resolved_locale();
        let row_background = if selected {
            sidebar_selected_session_background(cx.theme().sidebar_accent, cx.theme().is_dark())
        } else if move_selected {
            sidebar_move_selected_background(cx.theme().sidebar_accent, cx.theme().is_dark())
        } else {
            cx.theme().transparent
        };
        let row_foreground = if selected || move_selected {
            cx.theme().sidebar_foreground
        } else {
            sidebar_unselected_session_foreground(
                cx.theme().sidebar_foreground,
                cx.theme().is_dark(),
            )
        };
        let is_dark = cx.theme().is_dark();
        let session_hover_key = motion::hover_key(
            "sidebar-session",
            rt.scoped_hover_target(&session_id_string),
        );

        if renaming {
            let rename_error = self.sidebar_rename_error.clone();
            let select_id = session_id_string.clone();
            return v_flex()
                .id(rt.scoped_raw_id(format!("sidebar-rename-{session_id_string}")))
                .relative()
                .min_h(px(32.0))
                .w_full()
                .min_w_0()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .rounded(px(8.0))
                .bg(row_background)
                .py_1()
                .when(batch_mode, |this| this.pl(px(28.0)).pr_2())
                .when(!batch_mode, |this| this.pr_2())
                .on_key_down(workbench_listener(
                    workbench.clone(),
                    Self::on_sidebar_rename_key_down,
                ))
                .when(batch_mode, |this| {
                    let toggle_workbench = workbench.clone();
                    this.child(
                        div()
                            .id(rt.scoped_raw_id(format!(
                                "sidebar-rename-select-{session_id_string}"
                            )))
                            .absolute()
                            .left_2()
                            .top(px(9.0))
                            .cursor_pointer()
                            .child(sidebar_selection_indicator(
                                if batch_selected {
                                    SidebarSelectionState::Checked
                                } else {
                                    SidebarSelectionState::Unchecked
                                },
                                cx,
                            ))
                            .on_click(workbench_listener(
                                toggle_workbench,
                                move |this, _, _, cx| {
                                    this.sidebar_state.toggle_selected(select_id.clone());
                                    cx.notify();
                                },
                            )),
                    )
                })
                .child(
                    h_flex()
                        .min_w_0()
                        .items_center()
                        .gap_2()
                        .pl(px(SIDEBAR_WORKSPACE_SESSION_CARD_OVERHANG))
                        .when_some(worktree_tooltip.clone(), |this, (tooltip, state)| {
                            this.child(
                                div()
                                    .id(rt.scoped_raw_id(format!(
                                        "sidebar-session-worktree-{session_id_string}"
                                    )))
                                    .tooltip(move |window, cx| {
                                        Tooltip::new(tooltip.clone()).build(window, cx)
                                    })
                                    .child(
                                        sidebar_icon("icons/vibex/git-branch.svg")
                                            .size(px(12.0))
                                            .text_color(
                                                state.map_or(
                                                    cx.theme().accent_foreground,
                                                    |state| {
                                                        sidebar_worktree_lifecycle_color(state, cx)
                                                    },
                                                ),
                                            ),
                                    ),
                            )
                        })
                        .child(sidebar_agent_logo(sidebar_agent_id.as_str(), selected, cx))
                        .child(
                            Input::new(&self.sidebar_rename_input)
                                .small()
                                .h(px(24.0))
                                .flex_1()
                                .min_w_0()
                                .disabled(is_focal && self.agent_action_pending),
                        ),
                )
                .when_some(rename_error, |this, error| {
                    this.child(
                        div()
                            .pt_1()
                            .pl(px(22.0))
                            .pr_1()
                            .text_xs()
                            .text_color(cx.theme().danger)
                            .child(locale::localize_error_message(&error)),
                    )
                })
                .anchor_scroll(selected.then(|| self.selected_session_scroll_anchor.clone()))
                .into_any_element();
        }

        let select_session_id = session.id.clone();
        let select_session_item = session_item.clone();
        let click_rt_id = runtime_id.clone();
        let batch_id = session_id_string.clone();
        let pin_session_id = session.id.clone();
        let pin_rt_id = runtime_id.clone();
        let rename_session_id = session.id.clone();
        let rename_rt_id = runtime_id.clone();
        let archive_session_id = session.id.clone();
        let archive_rt_id = runtime_id.clone();
        let context_auto_continue_id = session.id.clone();
        let context_fork_id = session.id.clone();
        // Every value below describes the rows the menu would act on: the whole
        // shift/ctrl selection when the right click landed inside one, and this
        // row alone otherwise. A batch reads its own state, so a check mark, a
        // pin verb, or a disabled item is never borrowed from the clicked row.
        let batch_session_ids = batch_selection
            .as_ref()
            .map(|slice| slice.session_ids.as_ref().clone());
        let batch_session_count = batch_session_ids.as_ref().map_or(0, Vec::len);
        let batch_label = |label: &str| match batch_session_count {
            0 => label.to_string(),
            count => sidebar_batch_menu_label(resolved_locale, label, count),
        };
        let batch_group_candidates = batch_selection
            .as_ref()
            .map(|slice| slice.group_candidates.clone())
            .unwrap_or_default();
        let batch_has_group_members = batch_selection
            .as_ref()
            .is_some_and(|slice| slice.has_group_members);
        let mutation_pending = is_focal && self.agent_action_pending;
        let session_deletion_pending = is_focal
            && self
                .pending_session_deletion_ids
                .contains(session.id.as_str());
        let batch_deletion_pending = batch_selection
            .as_ref()
            .is_some_and(|slice| slice.deletion_pending);
        // An archive already in flight has nothing to do with a second click, so
        // the item follows the clicked row and the selection it stands for.
        let session_archive_pending = is_focal
            && self
                .pending_session_archive_ids
                .contains(session.id.as_str());
        let batch_archive_pending = batch_selection
            .as_ref()
            .is_some_and(|slice| slice.archive_pending);
        let archive_pending = session_archive_pending || batch_archive_pending;
        // A fork holds the same window-wide action lock every other Agent
        // mutation does, and a row already being deleted has nothing worth
        // forking, so the item follows both states.
        let fork_disabled = mutation_pending
            || self.fork_session_pending
            || session_deletion_pending
            || batch_deletion_pending;
        let auto_continue_enabled = match batch_selection.as_ref() {
            Some(slice) => slice.auto_continue_enabled,
            None if is_focal => self.auto_continue_enabled(&session.id),
            None => {
                rt.session_auto_continue_enabled(session.id.as_str(), session.project_id.as_str())
            }
        };
        let auto_continue_paused = match batch_selection.as_ref() {
            Some(slice) => slice.auto_continue_paused,
            None if is_focal => self
                .auto_continue_paused_session_ids
                .contains(session.id.as_str()),
            None => rt.session_auto_continue_paused(session.id.as_str()),
        };
        let auto_continue_label =
            batch_label(locale::text("Auto continue", "自动继续", "自動繼續"));
        let resume_auto_continue_label = batch_label(locale::text(
            "Resume auto continue",
            "恢复自动继续",
            "恢復自動繼續",
        ));
        let fork_label = batch_label(locale::text("Fork session", "分叉会话", "分支會話"));
        let context_clone_label = batch_label(locale::text(
            "Clone to Instance",
            "克隆到实例",
            "複製到執行個體",
        ));
        let archive_label = batch_label(locale::text("Archive", "归档", "封存"));
        let delete_label = batch_label(strings.sidebar_delete);
        let pin_label = {
            // The selection's own pin state decides the verb: a batch that is
            // not entirely pinned offers "Pin" and pins the rest with it.
            let pinned = batch_selection
                .as_ref()
                .map_or(pinned, |slice| slice.pinned);
            if pinned {
                strings.sidebar_unpin
            } else {
                strings.sidebar_pin
            }
        };
        let session_generating = display_state == AgentSessionState::Running;
        let has_unread_completion = !selected
            && !matches!(
                display_state,
                AgentSessionState::Running
                    | AgentSessionState::Initializing
                    | AgentSessionState::NeedsInput
                    | AgentSessionState::Error
            )
            && if is_focal && self.sessions_loaded {
                self.unread_agent_completion_session_ids
                    .contains(session.id.as_str())
            } else {
                rt.org_view.unread_session_ids.contains(session.id.as_str())
            };
        let scheduled_at_ms =
            self.scheduled_message_at_for_row(Some(rt), &session.id, display_state);
        let status_column = self.render_sidebar_status_column(
            SidebarSessionStatusColumn {
                prefix: "sidebar-session",
                runtime_id: Some(runtime_id.clone()),
                is_focal,
                session_id: session_id_string.clone(),
                display_state,
                auto_continue_enabled,
                auto_continue_paused,
                last_message_at_ms: session.last_message_at_ms,
                scheduled_at_ms,
                has_unread_completion,
                pinned,
                hover_group: editable.then(|| hover_group.clone()),
            },
            cx,
        );
        // The name of a session that exists only to wait for its scheduled
        // message comes from that message until the send actually leaves the
        // queue, so the manager's default `<agent> session` title never labels
        // the wait. A row that still carries that placeholder wears what the
        // reader typed instead: the placeholder is the manager's bookkeeping,
        // not a name, and drawing it made the title alternate with the typed
        // one as snapshots arrived.
        let row_title = if is_focal {
            self.pending_scheduled_session_title(session)
                .or_else(|| self.typed_session_title(session))
                .unwrap_or_else(|| session.title.clone())
        } else {
            session.title.clone()
        };
        let active_session_drag = self.sidebar_session_drag_state.clone().filter(|state| {
            cx.has_active_drag()
                && state.runtime_id == runtime_id
                && state.project_id == project_scope_id
        });
        let organization_drop_position =
            self.sidebar_organization_drop_position_for_runtime(&runtime_id, &session_item, cx);
        let active_drop_after = organization_drop_position
            .and_then(|position| match position {
                SidebarOrganizationDropPosition::Before => Some(false),
                SidebarOrganizationDropPosition::After => Some(true),
                SidebarOrganizationDropPosition::Into => None,
            })
            .or_else(|| {
                self.sidebar_session_drop_target
                    .as_ref()
                    .and_then(|target| {
                        (cx.has_active_drag()
                            && target.runtime_id == runtime_id
                            && target.session_id == session.id)
                            .then_some(target.after)
                    })
            });
        // Animated hover wash: the row background blends from its rest state to
        // the hover wash over 150ms instead of snapping (theme state washes).
        let row_rest_background = if active_drop_after.is_some() {
            cx.theme().tokens.drop_target.into()
        } else if !selected && !move_selected && context_menu_hovered {
            theme::hover_wash(is_dark)
        } else {
            row_background
        };
        let drag_payload = SidebarSessionDrag {
            source_runtime_id: runtime_id.clone(),
            session_id: session.id.clone(),
            session_ids: drag_session_ids,
            workspace_id: session.workspace_id.as_str().to_string(),
            project_id: project_scope_id.clone(),
            label: row_title.clone().into(),
            agent_id: sidebar_agent_id.as_str().to_string(),
            pinned,
            group_id: group_id.map(str::to_string),
        };
        let active_control_marks = is_focal
            .then(|| {
                self.render_sidebar_active_control_marks(&session_id_string, "sidebar-session", cx)
            })
            .flatten();
        // The running cue reaches the title itself: while the Agent generates,
        // the label runs the same sweep the timeline's thinking row does, at the
        // shared pace and spread, and the light in the status column and the
        // light on the text read as one state in two places. The sweep repeats
        // for as long as it is mounted, so only a row that is actually
        // generating takes it; every other row keeps a static title that asks
        // for no frames. Like the tab title, the sweep yields to the timeline's
        // frame gate so every running label stops asking for frames together.
        // The row is built by a run that hands its builder a window, but the
        // row itself is assembled here; the workbench already knows which
        // window it is bound to, and that is the one whose frame budget the
        // sweep has to respect.
        let row_title: AnyElement = if session_generating && self.live_label_frame_gate.animating()
        {
            ShimmerText::new(row_title)
                .id(rt.scoped_raw_id(format!("sidebar-session-title-{session_id_string}")))
                .duration(TIMELINE_SHIMMER_SWEEP)
                .spread(TIMELINE_SHIMMER_SPREAD)
                .into_any_element()
        } else {
            row_title.into_any_element()
        };
        let reorder_offset = active_session_drag
            .as_ref()
            .filter(|drag| drag.flat_preview_enabled)
            .and_then(|drag| {
                sidebar_reorder_row_offset(
                    &drag.original_ids,
                    &drag.preview_ids,
                    session.id.as_str(),
                )
            })
            .map(|rows| {
                px(rows as f32 * (SIDEBAR_REORDER_ROW_HEIGHT + SIDEBAR_SESSION_REORDER_GAP))
            });
        let reorder_animation_id = active_session_drag
            .as_ref()
            .zip(
                self.sidebar_session_drop_target
                    .as_ref()
                    .filter(|target| target.runtime_id == runtime_id),
            )
            .map(|(drag, target)| {
                format!(
                    "sidebar-session-reorder-{}-{}-{}-{}-{}",
                    runtime_id,
                    drag.session_id.as_str(),
                    target.session_id.as_str(),
                    target.after,
                    session.id.as_str()
                )
            });
        let drag_entity = workbench.clone();
        let drag_target_rt_id = runtime_id.clone();
        let drag_target_session_id = session.id.clone();
        let drag_target_project_id = project_scope_id;
        let folder_drag_target_rt_id = runtime_id.clone();
        let folder_drag_target_session_id = session.id.as_str().to_string();
        let group_drag_target_rt_id = runtime_id.clone();
        let group_drag_target_session_id = session.id.as_str().to_string();
        let release_session_id = session.id.clone();
        let release_workspace_id = session.workspace_id.as_str().to_string();
        let release_out_session_id = session.id.clone();
        let release_out_workspace_id = session.workspace_id.as_str().to_string();
        // This row is the landing zone for its own drop, and for a mouse-up that
        // never reached another row. The row the pointer released on decides
        // which group keeps the sessions, so both carry this row's id.
        let drop_landed_on = session_id_string.clone();
        let release_landed_on = session_id_string.clone();
        let selection_indicator_state = if batch_selected {
            SidebarSelectionState::Checked
        } else {
            SidebarSelectionState::Unchecked
        };
        let session_row_selector = rt.debug_selector("sidebar-session-row", &session_id_string);
        let session_select_selector =
            rt.debug_selector("sidebar-session-select", &session_id_string);
        let session_logo_selector = rt.debug_selector("sidebar-session-logo", &session_id_string);

        let row_owns_fill =
            selected || move_selected || active_drop_after.is_some() || context_menu_hovered;
        let row = div()
            .id(rt.scoped_raw_id(format!("sidebar-session-row-{session_id_string}")))
            .debug_selector(move || session_row_selector.clone())
            .when_some(row_focus.clone(), |row, focus| {
                row.track_focus(&focus)
                    .tab_index(0)
                    .focus_visible(|style| style.border_1().border_color(cx.theme().ring))
            })
            .when(is_focal && self.delegated_has_children(&session_id_string), |row| {
                row.aria_expanded(!branch_collapsed)
            })
            .when(is_focal, |row| {
                row.on_key_down(workbench_listener(
                    workbench.clone(),
                    move |this, event: &KeyDownEvent, window, cx| {
                        let key = event.keystroke.key.as_str();
                        if matches!(
                            key,
                            "left" | "right" | "up" | "down" | "home" | "end" | "enter" | "space"
                        ) {
                            cx.stop_propagation();
                            this.delegated_tree_key(&key_session_id, key, window, cx);
                        }
                    },
                ))
            })
            .group(hover_group.clone())
            .relative()
            .h(px(SIDEBAR_SESSION_ROW_HEIGHT))
            .min_h(px(SIDEBAR_SESSION_ROW_HEIGHT))
            .w_full()
            .min_w_0()
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .anchor_scroll(selected.then(|| self.selected_session_scroll_anchor.clone()))
            .rounded(px(8.0))
            .bg(row_rest_background)
            .on_hover(motion::hover_track_row_listener(
                workbench_id,
                SIDEBAR_SESSION_LIST_HOVER_TRACK,
                session_hover_key.clone(),
                row_owns_fill,
            ))
            .on_prepaint(motion::hover_track_row_prepaint(
                SIDEBAR_SESSION_LIST_HOVER_TRACK,
                session_hover_key,
                8.0,
                row_owns_fill,
            ))
            .when_some(active_drop_after, |this, after| {
                this.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .h(px(2.0))
                        .bg(cx.theme().drag_border)
                        .map(|line| if after { line.bottom_0() } else { line.top_0() }),
                )
            })
            .when(reorder_enabled && editable, |this| {
                this.on_mouse_up(
                    MouseButton::Left,
                    workbench_listener(workbench.clone(), move |this, _, _, cx| {
                        this.finish_sidebar_session_drag(
                            &release_workspace_id,
                            &release_session_id,
                            Some(release_landed_on.as_str()),
                            cx,
                        );
                    }),
                )
                .on_mouse_up_out(
                    MouseButton::Left,
                    workbench_listener(workbench.clone(), move |_, _, window, cx| {
                        // Released away from this row: whatever the pointer was
                        // over gets the first chance at the drop.
                        //
                        // This listener runs in the capture phase, which GPUI
                        // dispatches before the row under the pointer sees the
                        // release in the bubble phase. Resolving the drop here
                        // would therefore always win: the row the user dropped
                        // on would find the drag state already taken and drop
                        // the gesture, which is exactly how a session dragged
                        // onto a group member bounced back to where it started.
                        // Deferring to the end of the effect cycle gives the
                        // target's drop handler the first word; by then a row
                        // that took the drop has cleared the drag state, and
                        // this call leaves it alone.
                        let workspace_id = release_out_workspace_id.clone();
                        let session_id = release_out_session_id.clone();
                        cx.defer_in(window, move |this, _, cx| {
                            this.finish_sidebar_session_drag(
                                &workspace_id,
                                &session_id,
                                None,
                                cx,
                            );
                        });
                    }),
                )
                .on_drag(drag_payload, move |drag, cursor_offset, _, cx| {
                    cx.stop_propagation();
                    let _ = drag_entity.update(cx, |this, cx| {
                        this.start_sidebar_session_drag(drag, f32::from(cursor_offset.y), cx);
                    });
                    cx.new(|_| drag.clone())
                })
                .on_drag_move(workbench_listener(
                    workbench.clone(),
                    move |this, event: &DragMoveEvent<SidebarSessionDrag>, _, cx| {
                        let position = event.event.position;
                        let inside_target = position.x
                            >= event.bounds.left() - px(SIDEBAR_DRAG_HORIZONTAL_SLOP)
                            && position.x
                                <= event.bounds.right() + px(SIDEBAR_DRAG_HORIZONTAL_SLOP)
                            && position.y
                                >= event.bounds.top() - px(SIDEBAR_SESSION_REORDER_GAP / 2.0)
                            && position.y
                                <= event.bounds.bottom() + px(SIDEBAR_SESSION_REORDER_GAP / 2.0);
                        if !inside_target {
                            return;
                        }
                        let drag = event.drag(cx).clone();
                        if drag.source_runtime_id != drag_target_rt_id {
                            return;
                        }
                        cx.stop_propagation();
                        let next = (inside_target
                            && !drag
                                .session_ids
                                .iter()
                                .any(|id| id == drag_target_session_id.as_str())
                            && drag.project_id == drag_target_project_id
                            && drag.pinned == pinned)
                            .then_some(SidebarSessionDropTarget {
                                runtime_id: drag_target_rt_id.clone(),
                                session_id: drag_target_session_id.clone(),
                                after: position.y >= event.bounds.center().y,
                            });
                        if let Some(next) = next {
                            this.preview_sidebar_session_reorder(
                                &drag,
                                &next.session_id,
                                next.after,
                                cx,
                            );
                        }
                    },
                ))
                .on_drag_move(workbench_listener(
                    workbench.clone(),
                    move |this, event: &DragMoveEvent<SidebarFolderDrag>, _, cx| {
                        if !event.bounds.contains(&event.event.position) {
                            return;
                        }
                        let drag = event.drag(cx);
                        if drag.source_runtime_id != folder_drag_target_rt_id {
                            return;
                        }
                        let drag_folder_id = drag.folder_id.clone();
                        cx.stop_propagation();
                        this.set_sidebar_organization_drop_target_for_runtime(
                            folder_drag_target_rt_id.clone(),
                            vec![SidebarOrganizationItem::Folder(drag_folder_id)],
                            SidebarOrganizationItem::Session(
                                folder_drag_target_session_id.clone(),
                            ),
                            if event.event.position.y >= event.bounds.center().y {
                                SidebarOrganizationDropPosition::After
                            } else {
                                SidebarOrganizationDropPosition::Before
                            },
                            cx,
                        );
                    },
                ))
                // A group is a leaf like a session, so this row is where a
                // dragged group lands next to one.
                .on_drag_move(workbench_listener(
                    workbench.clone(),
                    move |this, event: &DragMoveEvent<SidebarGroupDrag>, _, cx| {
                        if !event.bounds.contains(&event.event.position) {
                            return;
                        }
                        let drag = event.drag(cx);
                        if drag.source_runtime_id != group_drag_target_rt_id {
                            return;
                        }
                        let drag_group_id = drag.group_id.clone();
                        cx.stop_propagation();
                        this.set_sidebar_organization_drop_target_for_runtime(
                            group_drag_target_rt_id.clone(),
                            vec![SidebarOrganizationItem::Group(drag_group_id)],
                            SidebarOrganizationItem::Session(
                                group_drag_target_session_id.clone(),
                            ),
                            if event.event.position.y >= event.bounds.center().y {
                                SidebarOrganizationDropPosition::After
                            } else {
                                SidebarOrganizationDropPosition::Before
                            },
                            cx,
                        );
                    },
                ))
            })
            .on_drop(workbench_listener(
                workbench.clone(),
                move |this, drag: &SidebarSessionDrag, _, cx| {
                    this.finish_sidebar_session_drag(
                        &drag.workspace_id,
                        &drag.session_id,
                        Some(drop_landed_on.as_str()),
                        cx,
                    );
                    cx.stop_propagation();
                },
            ))
            .on_drop(workbench_listener(
                workbench.clone(),
                |this, drag: &SidebarFolderDrag, _, cx| {
                    this.finish_sidebar_folder_drag(&drag.folder_id, cx);
                    cx.stop_propagation();
                },
            ))
            .on_drop(workbench_listener(
                workbench.clone(),
                |this, drag: &SidebarGroupDrag, _, cx| {
                    this.finish_sidebar_group_drag(&drag.group_id, cx);
                    cx.stop_propagation();
                },
            ))
            .when(
                active_session_drag
                    .as_ref()
                    .is_some_and(|drag| drag.session_ids.contains(&session_id_string)),
                |this| this.opacity(0.45),
            )
            .child(
                h_flex()
                    .id(rt.scoped_raw_id(format!("sidebar-session-select-{session_id_string}")))
                    .debug_selector(move || session_select_selector.clone())
                    .size_full()
                    .min_w_0()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .on_click(workbench_listener(
                        workbench.clone(),
                        move |this, event: &ClickEvent, window, cx| {
                        if let Some(focus) = row_focus.as_ref() {
                            window.focus(focus, cx);
                        }
                        this.clear_sidebar_context_menu_target(cx);
                        if batch_mode {
                            this.toggle_single_batch_session_for_runtime(
                                &click_rt_id,
                                batch_id.clone(),
                                cx,
                            );
                        } else {
                            let modifiers = event.modifiers();
                            if editable
                                && event.click_count() >= 2
                                && !modifiers.shift
                                && !modifiers.control
                                && !modifiers.platform
                            {
                                if is_focal {
                                    this.begin_sidebar_rename(
                                        select_session_id.clone(),
                                        window,
                                        cx,
                                    );
                                } else {
                                    this.begin_sidebar_rename_for_runtime(
                                        click_rt_id.clone(),
                                        select_session_id.clone(),
                                        window,
                                        cx,
                                    );
                                }
                                return;
                            }
                            if is_focal {
                                // Alt-click opens the row in a split to the right
                                // of the session being read. With nothing to
                                // split beside — no selection, or the row is the
                                // selection — it is an ordinary click. A split
                                // already at its pane limit refuses in place: the
                                // reader stays on the split and is told why,
                                // rather than being navigated away from it.
                                if modifiers.alt
                                    && !modifiers.shift
                                    && !modifiers.control
                                    && !modifiers.platform
                                {
                                    match this
                                        .open_in_split_availability(select_session_id.as_str())
                                    {
                                        OpenInSplitAvailability::Available => {
                                            if this.open_in_split(
                                                select_session_id.as_str(),
                                                vibex_desktop_model::SplitDirection::Horizontal,
                                                cx,
                                            ) {
                                                return;
                                            }
                                        }
                                        OpenInSplitAvailability::PaneLimitReached => {
                                            hint_layer::push_if_mounted(
                                                window,
                                                hint_notification(
                                                    NotificationType::Info,
                                                    ad_hoc_split_pane_limit_notice(),
                                                )
                                                .id::<AdHocSplitPaneLimitNotification>()
                                                .autohide(true),
                                                cx,
                                            );
                                            return;
                                        }
                                        OpenInSplitAvailability::NothingToSplitBeside => {}
                                    }
                                }
                                if this.update_sidebar_move_selection(
                                    select_session_item.clone(),
                                    modifiers.shift,
                                    modifiers.control || modifiers.platform,
                                    cx,
                                ) {
                                    return;
                                }
                                this.select_session(select_session_id.clone(), cx);
                            } else {
                                this.select_scoped_session(
                                    click_rt_id.clone(),
                                    select_session_id.clone(),
                                    cx,
                                );
                            }
                        }
                    }))
                    .context_menu({
                        let menu_spec = SidebarSessionContextMenuSpec {
                            workbench: workbench.clone(),
                            runtime_id: runtime_id.clone(),
                            session_id: context_auto_continue_id,
                            fork_session_id: context_fork_id,
                            is_focal,
                            editable,
                            strings,
                            resolved_locale,
                            open_in_split_available,
                            session_group_membership,
                            session_group_candidates,
                            selection_group_creation,
                            batch_session_ids,
                            batch_session_count,
                            batch_group_candidates,
                            batch_has_group_members,
                            mutation_pending,
                            session_deletion_pending,
                            archive_pending,
                            fork_disabled,
                            auto_continue_enabled,
                            auto_continue_paused,
                            auto_continue_label,
                            resume_auto_continue_label,
                            fork_label,
                            context_clone_label,
                            archive_label,
                            delete_label,
                            pin_label,
                        };
                        move |menu, window, cx| {
                            Self::build_sidebar_session_context_menu(&menu_spec, menu, window, cx)
                        }
                    })
                    .when(batch_mode, |this| this.pl(px(28.0)).pr_2())
                    .when(!batch_mode, |this| this.pr_2())
                    .text_color(row_foreground)
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap_2()
                            .pl(px(SIDEBAR_WORKSPACE_SESSION_CARD_OVERHANG))
                            .when_some(worktree_tooltip, |this, (tooltip, state)| {
                                this.child(
                                    div()
                                        .id(rt.scoped_raw_id(format!(
                                            "sidebar-session-worktree-{session_id_string}"
                                        )))
                                        .tooltip(move |window, cx| {
                                            Tooltip::new(tooltip.clone()).build(window, cx)
                                        })
                                        .child(
                                            sidebar_icon("icons/vibex/git-branch.svg")
                                                .size(px(12.0))
                                                .text_color(state.map_or(
                                                    cx.theme().accent_foreground,
                                                    |state| {
                                                        sidebar_worktree_lifecycle_color(state, cx)
                                                    },
                                                )),
                                        ),
                                )
                            })
                            .child(
                                div()
                                    .debug_selector(move || session_logo_selector.clone())
                                    .flex_none()
                                    .opacity(if selected { 1.0 } else { 0.90 })
                                    .group_hover(&hover_group, |style| style.opacity(1.0))
                                    .child(sidebar_agent_logo(sidebar_agent_id.as_str(), true, cx)),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        h_flex()
                                            .min_w_0()
                                            .items_center()
                                            .gap_1p5()
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_sm()
                                                    .when(selected, |this| this.font_semibold())
                                                    .group_hover(&hover_group, |style| {
                                                        style.text_color(cx.theme().sidebar_foreground)
                                                    })
                                                    .child(row_title),
                                            )
                                            .when_some(active_control_marks, |this, marks| {
                                                this.child(marks)
                                            })
                                            .when_some(
                                                if is_focal {
                                                    self.render_sidebar_bot_session_badge(
                                                        &session.id,
                                                        cx,
                                                    )
                                                    .or_else(|| {
                                                        (!self.sessions_loaded
                                                            || self
                                                                .bot_shell
                                                                .is_awaiting_backend_snapshot())
                                                            .then(|| {
                                                                self.render_mirrored_sidebar_bot_session_badge(
                                                                    rt,
                                                                    &session.id,
                                                                    cx,
                                                                )
                                                            })
                                                            .flatten()
                                                    })
                                                } else {
                                                    self.render_mirrored_sidebar_bot_session_badge(
                                                        rt,
                                                        &session.id,
                                                        cx,
                                                    )
                                                },
                                                |this, badge| this.child(badge),
                                            )
                                            .when_some(
                                                self.render_sidebar_side_chat_badge(&session.id, cx),
                                                |this, badge| this.child(badge),
                                            ),
                                    )
                                    // The branch reports itself on the title
                                    // column's second row, the way a child row
                                    // reports its own branch: the line belongs
                                    // to the branch and must not inherit the
                                    // title's truncation or its hover color.
                                    .when_some(branch_summary, |column, summary| {
                                        let color = if summary.asks_for_user {
                                            cx.theme().warning
                                        } else {
                                            cx.theme().muted_foreground
                                        };
                                        column.child(
                                            div()
                                                .truncate()
                                                .text_xs()
                                                .text_color(color)
                                                .child(summary.line),
                                        )
                                    }),
                            )
                            .children(disclosure),
                    )
                    .child(status_column),
            )
            .when(batch_mode, |this| {
                this.child(
                    div()
                        .id(rt.scoped_raw_id(format!(
                            "sidebar-session-check-{session_id_string}"
                        )))
                        .absolute()
                        .left_2()
                        .top(px(7.0))
                        .child(sidebar_selection_indicator(selection_indicator_state, cx)),
                )
            })
            .when(!batch_mode && editable, |this| {
                this.child(
                    h_flex()
                        .id(rt.scoped_raw_id(format!(
                            "sidebar-session-actions-{session_id_string}"
                        )))
                        .absolute()
                        .right_1()
                        .top(px(8.0))
                        .h(px(24.0))
                        .w(px(76.0))
                        .items_center()
                        .justify_end()
                        .gap(px(2.0))
                        .invisible()
                        .group_hover(&hover_group, |style| style.visible())
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(
                            Button::new(rt.scoped_raw_id(format!(
                                "sidebar-pin-{session_id_string}"
                            )))
                            .xsmall()
                            .ghost()
                            .compact()
                            .w(px(24.0))
                            .h(px(24.0))
                            .icon(if pinned {
                                sidebar_icon("icons/vibex/pin.svg")
                                    .text_color(cx.theme().warning)
                            } else {
                                sidebar_icon("icons/vibex/pin.svg")
                            })
                            .tooltip(pin_label)
                            .on_click(workbench_listener(
                                workbench.clone(),
                                move |this, _, _, cx| {
                                    if is_focal {
                                        this.toggle_session_pin(&pin_session_id, cx)
                                    } else {
                                        this.toggle_session_pin_for_runtime(
                                            &pin_rt_id,
                                            &pin_session_id,
                                            cx,
                                        )
                                    }
                                },
                            )),
                        )
                        .child(
                            Button::new(rt.scoped_raw_id(format!(
                                "sidebar-rename-{session_id_string}"
                            )))
                            .xsmall()
                            .ghost()
                            .compact()
                            .w(px(24.0))
                            .h(px(24.0))
                            .icon(sidebar_icon("icons/vibex/pencil.svg"))
                            .tooltip(strings.sidebar_rename)
                            .disabled(mutation_pending)
                            .on_click(workbench_listener(
                                workbench.clone(),
                                move |this, _, window, cx| {
                                    if is_focal {
                                        this.begin_sidebar_rename(
                                            rename_session_id.clone(),
                                            window,
                                            cx,
                                        )
                                    } else {
                                        this.begin_sidebar_rename_for_runtime(
                                            rename_rt_id.clone(),
                                            rename_session_id.clone(),
                                            window,
                                            cx,
                                        )
                                    }
                                },
                            )),
                        )
                        .child(
                            Button::new(rt.scoped_raw_id(format!(
                                "sidebar-archive-{session_id_string}"
                            )))
                            .xsmall()
                            .ghost()
                            .compact()
                            .w(px(24.0))
                            .h(px(24.0))
                            .icon(sidebar_icon("icons/vibex/package.svg"))
                            .tooltip(locale::text("Archive", "归档", "封存"))
                            .disabled(session_archive_pending)
                            .on_click(workbench_listener(
                                workbench.clone(),
                                move |this, _, _, cx| {
                                    if is_focal {
                                        this.archive_session(archive_session_id.clone(), cx)
                                    } else {
                                        this.archive_session_for_runtime(
                                            &archive_rt_id,
                                            archive_session_id.clone(),
                                            cx,
                                        )
                                    }
                                },
                            )),
                        ),
                )
            });
        if let (Some(offset), Some(animation_id)) = (reorder_offset, reorder_animation_id) {
            Transition::new(SIDEBAR_REORDER_TRANSITION_DURATION)
                .ease(motion::EASE_RESORT.easing())
                .slide_y(offset, px(0.0))
                .apply(row, animation_id)
                .into_any_element()
        } else {
            row.into_any_element()
        }
    }

    fn build_sidebar_session_context_menu(
        spec: &SidebarSessionContextMenuSpec,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let context_entity = spec.workbench.clone();
        let context_rt_id = spec.runtime_id.clone();
        let context_menu_session_id = spec.session_id.as_str().to_string();
        let menu_session_id_string = context_menu_session_id.clone();
        let context_auto_continue_id = spec.session_id.clone();
        let context_pin_id = spec.session_id.clone();
        let context_rename_id = spec.session_id.clone();
        let context_fork_id = spec.fork_session_id.clone();
        let context_archive_id = spec.session_id.clone();
        let context_delete_id = spec.session_id.clone();
        let is_focal = spec.is_focal;
        let editable = spec.editable;
        let strings = spec.strings;
        let resolved_locale = spec.resolved_locale;
        let open_in_split_available = spec.open_in_split_available;
        let session_group_membership = spec.session_group_membership.clone();
        let session_group_candidates = spec.session_group_candidates.clone();
        let selection_group_creation = spec.selection_group_creation.clone();
        let batch_session_ids = spec.batch_session_ids.clone();
        let batch_session_count = spec.batch_session_count;
        let batch_group_candidates = spec.batch_group_candidates.clone();
        let batch_has_group_members = spec.batch_has_group_members;
        let mutation_pending = spec.mutation_pending;
        let session_deletion_pending = spec.session_deletion_pending;
        let archive_pending = spec.archive_pending;
        let fork_disabled = spec.fork_disabled;
        let auto_continue_enabled = spec.auto_continue_enabled;
        let auto_continue_paused = spec.auto_continue_paused;
        let auto_continue_label = spec.auto_continue_label.clone();
        let resume_auto_continue_label = spec.resume_auto_continue_label.clone();
        let fork_label = spec.fork_label.clone();
        let context_clone_label = spec.context_clone_label.clone();
        let archive_label = spec.archive_label.clone();
        let delete_label = spec.delete_label.clone();
        let pin_label = spec.pin_label;
        let menu_entity = cx.entity();
        Self::bind_sidebar_context_menu_target_for_runtime(
            &menu_entity,
            context_rt_id.clone(),
            SidebarContextMenuTarget::Session(context_menu_session_id.clone()),
            &context_entity,
            window,
            cx,
        );
        let _ = context_entity.update(cx, |this, cx| this.begin_sidebar_menu_hover(cx));
        Self::hold_sidebar_hover_preview_for_menu(&menu_entity, &context_entity, window, cx);
        let batch_ids = batch_session_ids.clone();
        let batch_count = batch_session_count;
        let auto_continue_entity = context_entity.clone();
        let auto_continue_rt_id = context_rt_id.clone();
        let auto_continue_id = context_auto_continue_id.clone();
        let auto_continue_targets = batch_ids.clone();
        let resume_auto_continue_entity = context_entity.clone();
        let resume_auto_continue_id = context_auto_continue_id.clone();
        let resume_auto_continue_targets = batch_ids.clone();
        let clone_entity = context_entity.clone();
        let clone_single_id = context_pin_id.clone();
        let clone_batch_targets = batch_ids.clone();
        let (has_clone_targets, clone_disabled) = if is_focal {
            context_entity
                .upgrade()
                .map(|this| {
                    this.read_with(cx, |this, _| {
                        let has = this.has_clone_target_instances();
                        let valid = match clone_batch_targets.as_ref() {
                            Some(ids) => this.batch_selection_is_single_project(ids),
                            None => this
                                .registered_session(clone_single_id.as_str())
                                .is_some_and(|s| !s.is_terminal()),
                        };
                        (has, !valid)
                    })
                })
                .unwrap_or((false, true))
        } else {
            (false, true)
        };
        let clone_label = context_clone_label.clone();
        let pin_entity = context_entity.clone();
        let pin_menu_rt_id = context_rt_id.clone();
        let pin_id = context_pin_id.clone();
        let pin_targets = batch_ids.clone();
        let rename_entity = context_entity.clone();
        let rename_menu_rt_id = context_rt_id.clone();
        let rename_id = context_rename_id.clone();
        let fork_entity = context_entity.clone();
        let fork_id = context_fork_id.clone();
        let fork_targets = batch_ids.clone();
        let archive_entity = context_entity.clone();
        let archive_menu_rt_id = context_rt_id.clone();
        let archive_id = context_archive_id.clone();
        let archive_targets = batch_ids.clone();
        let delete_entity = context_entity.clone();
        let delete_menu_rt_id = context_rt_id.clone();
        let delete_id = context_delete_id.clone();
        let delete_targets = batch_ids.clone();
        let mut menu = menu.item(
            PopupMenuItem::new(auto_continue_label.clone())
                .checked(auto_continue_enabled)
                .disabled(!editable)
                .on_click(move |_, _, cx| {
                    let _ = auto_continue_entity.update(cx, |this, cx| {
                        if is_focal {
                            match auto_continue_targets.clone() {
                                Some(session_ids) => this.set_auto_continue_enabled_for_sessions(
                                    &session_ids,
                                    !auto_continue_enabled,
                                    cx,
                                ),
                                None => this.set_auto_continue_enabled(
                                    auto_continue_id.clone(),
                                    !auto_continue_enabled,
                                    cx,
                                ),
                            }
                        } else {
                            this.set_auto_continue_enabled_for_runtime(
                                &auto_continue_rt_id,
                                auto_continue_id.clone(),
                                !auto_continue_enabled,
                                cx,
                            );
                        }
                    });
                }),
        );
        if is_focal && auto_continue_paused {
            menu = menu.item(
                PopupMenuItem::new(resume_auto_continue_label.clone()).on_click(move |_, _, cx| {
                    let _ = resume_auto_continue_entity.update(cx, |this, cx| {
                        match resume_auto_continue_targets.clone() {
                            Some(session_ids) => {
                                this.resume_auto_continue_for_sessions(&session_ids, cx)
                            }
                            None => this.resume_auto_continue(&resume_auto_continue_id, cx),
                        }
                    });
                }),
            );
        }
        if is_focal && batch_ids.is_some() {
            // Every command below covers the whole selection, so
            // the membership items speak for all of it too.
            let create_entity = context_entity.clone();
            menu = menu.separator().item(
                PopupMenuItem::new(sidebar_group_creation_menu_label(
                    resolved_locale,
                    batch_count,
                ))
                .icon(sidebar_icon("icons/vibex/layers.svg"))
                // A group holds one Worktree, so a selection
                // spanning Worktrees has no group to become.
                .disabled(selection_group_creation.is_none())
                .on_click(move |_, window, cx| {
                    let _ = create_entity.update(cx, |this, cx| {
                        this.create_session_group_from_move_selection(window, cx)
                    });
                }),
            );
            if batch_has_group_members {
                let leave_entity = context_entity.clone();
                let leave_targets = batch_ids.clone();
                menu = menu.item(
                    PopupMenuItem::new(locale::text(
                        "Remove from session group",
                        "移出会话组",
                        "移出會話組",
                    ))
                    .icon(sidebar_icon("icons/vibex/layers.svg"))
                    .on_click(move |_, _, cx| {
                        let _ = leave_entity.update(cx, |this, cx| {
                            if let Some(session_ids) = leave_targets.clone() {
                                this.remove_sessions_from_groups_from_menu(&session_ids, cx);
                            }
                        });
                    }),
                );
            }
            if !batch_group_candidates.is_empty() {
                // The candidate groups live in a submenu, the
                // same shape the single-row menu uses, and every
                // selected session joins the chosen one.
                let candidates = batch_group_candidates.clone();
                let submenu_entity = context_entity.clone();
                let submenu_targets = batch_ids.clone();
                menu = menu.submenu_with_icon(
                    Some(sidebar_icon("icons/vibex/layers.svg")),
                    locale::text("Add to session group", "加入会话组", "加入會話組"),
                    window,
                    cx,
                    move |mut submenu, _window, _cx| {
                        for (candidate_id, candidate_name) in candidates.clone() {
                            let join_entity = submenu_entity.clone();
                            let join_targets = submenu_targets.clone();
                            submenu = submenu.item(
                                PopupMenuItem::new(candidate_name)
                                    .icon(sidebar_icon("icons/vibex/layers.svg"))
                                    .on_click(move |_, _, cx| {
                                        let _ = join_entity.update(cx, |this, cx| {
                                            if let Some(session_ids) = join_targets.clone() {
                                                this.add_sessions_to_group_from_menu(
                                                    &candidate_id,
                                                    &session_ids,
                                                    cx,
                                                );
                                            }
                                        });
                                    }),
                            );
                        }
                        submenu
                    },
                );
            }
        } else if let Some(membership) = session_group_membership.clone() {
            let leave_entity = context_entity.clone();
            let leave_rt_id = context_rt_id.clone();
            let leave_group_id = membership.clone();
            let leave_session_id = menu_session_id_string.clone();
            menu = menu.separator().item(
                PopupMenuItem::new(locale::text(
                    "Remove from session group",
                    "移出会话组",
                    "移出會話組",
                ))
                .icon(sidebar_icon("icons/vibex/layers.svg"))
                .disabled(!editable)
                .on_click(move |_, _, cx| {
                    let _ = leave_entity.update(cx, |this, cx| {
                        if is_focal {
                            this.remove_session_from_group_from_menu(
                                &leave_group_id,
                                &leave_session_id,
                                cx,
                            )
                        } else {
                            this.remove_sessions_from_groups_for_runtime(
                                &leave_rt_id,
                                std::slice::from_ref(&leave_session_id),
                                cx,
                            )
                        }
                    });
                }),
            );
        } else if !session_group_candidates.is_empty() && editable {
            // The candidate groups live in a submenu, the same
            // shape the file row uses for its advanced
            // properties, so the menu stays short and the
            // choices are one hover away.
            let candidates = session_group_candidates.clone();
            let submenu_entity = context_entity.clone();
            let submenu_rt_id = context_rt_id.clone();
            let submenu_session_id = menu_session_id_string.clone();
            menu = menu.separator().submenu_with_icon(
                Some(sidebar_icon("icons/vibex/layers.svg")),
                locale::text("Add to session group", "加入会话组", "加入會話組"),
                window,
                cx,
                move |mut submenu, _window, _cx| {
                    for (candidate_id, candidate_name) in candidates.clone() {
                        let join_entity = submenu_entity.clone();
                        let join_rt_id = submenu_rt_id.clone();
                        let join_session_id = submenu_session_id.clone();
                        submenu = submenu.item(
                            PopupMenuItem::new(candidate_name)
                                .icon(sidebar_icon("icons/vibex/layers.svg"))
                                .on_click(move |_, _, cx| {
                                    let _ = join_entity.update(cx, |this, cx| {
                                        if is_focal {
                                            this.add_session_to_group_from_menu(
                                                &candidate_id,
                                                &join_session_id,
                                                cx,
                                            )
                                        } else {
                                            this.add_sessions_to_group_for_runtime(
                                                &join_rt_id,
                                                &candidate_id,
                                                std::slice::from_ref(&join_session_id),
                                                cx,
                                            )
                                        }
                                    });
                                }),
                        );
                    }
                    submenu
                },
            );
        }
        if is_focal && batch_ids.is_none() {
            // An ad-hoc split is local and asks nothing of the
            // row's group or project, so every single row can
            // open in one beside the session being read.
            let split_session_id = menu_session_id_string.clone();
            let split_entity = context_entity.clone();
            menu = menu.separator().submenu_with_icon(
                Some(sidebar_icon("icons/vibex/columns-2.svg")),
                locale::text("Open in split", "在分屏中打开", "在分割中開啟"),
                window,
                cx,
                move |submenu, _window, _cx| {
                    let right_entity = split_entity.clone();
                    let right_session_id = split_session_id.clone();
                    let down_entity = split_entity.clone();
                    let down_session_id = split_session_id.clone();
                    submenu
                        .item(
                            PopupMenuItem::new(locale::text("Split right", "向右分屏", "向右分割"))
                                .icon(sidebar_icon("icons/vibex/chevrons-right.svg"))
                                .disabled(!open_in_split_available)
                                .on_click(move |_, _, cx| {
                                    let _ = right_entity.update(cx, |this, cx| {
                                        this.open_in_split(
                                            &right_session_id,
                                            vibex_desktop_model::SplitDirection::Horizontal,
                                            cx,
                                        )
                                    });
                                }),
                        )
                        .item(
                            PopupMenuItem::new(locale::text("Split down", "向下分屏", "向下分割"))
                                .icon(sidebar_icon("icons/vibex/chevrons-down-up.svg"))
                                .disabled(!open_in_split_available)
                                .on_click(move |_, _, cx| {
                                    let _ = down_entity.update(cx, |this, cx| {
                                        this.open_in_split(
                                            &down_session_id,
                                            vibex_desktop_model::SplitDirection::Vertical,
                                            cx,
                                        )
                                    });
                                }),
                        )
                },
            );
        }
        if is_focal && has_clone_targets {
            menu = menu.separator().item(
                PopupMenuItem::new(clone_label)
                    .icon(sidebar_icon("icons/vibex/monitor.svg"))
                    .disabled(clone_disabled)
                    .on_click(move |_, window, cx| {
                        let ids: Vec<VibexSessionId> = clone_batch_targets
                            .as_ref()
                            .map(|raw_ids| {
                                raw_ids
                                    .iter()
                                    .filter_map(|id| VibexSessionId::parse(id.as_str()).ok())
                                    .collect()
                            })
                            .unwrap_or_else(|| vec![clone_single_id.clone()]);
                        let _ = clone_entity.update(cx, |this, cx| {
                            this.open_session_clone_dialog(
                                session_clone::CloneSourceRequest::Sessions(ids),
                                window,
                                cx,
                            )
                        });
                    }),
            );
        }
        if is_focal
            && batch_ids.is_none()
            && let Ok(bot_session_id) = VibexSessionId::parse(context_menu_session_id.as_str())
        {
            menu = Self::append_bot_session_handover_menu_items(
                menu,
                bot_session_id,
                context_entity.clone(),
                window,
                cx,
            );
        }
        menu = menu.separator().item(
            PopupMenuItem::new(pin_label)
                .icon(sidebar_icon("icons/vibex/pin.svg"))
                .disabled(!editable)
                .on_click(move |_, _, cx| {
                    let _ = pin_entity.update(cx, |this, cx| {
                        if is_focal {
                            match pin_targets.clone() {
                                Some(session_ids) => {
                                    let pinned = session_ids.iter().all(|session_id| {
                                        this.sidebar_state.pinned_ids.contains(session_id)
                                    });
                                    this.set_sessions_pinned(&session_ids, !pinned, cx);
                                }
                                None => this.toggle_session_pin(&pin_id, cx),
                            }
                        } else {
                            this.toggle_session_pin_for_runtime(&pin_menu_rt_id, &pin_id, cx);
                        }
                    });
                }),
        );
        if batch_ids.is_none() {
            // Renaming one row out of a selection would leave the
            // other rows behind, so the item is only offered for
            // a single session.
            menu = menu.item(
                PopupMenuItem::new(strings.sidebar_rename)
                    .icon(sidebar_icon("icons/vibex/pencil.svg"))
                    .disabled(!editable || mutation_pending)
                    .on_click(move |_, window, cx| {
                        let _ = rename_entity.update(cx, |this, cx| {
                            if is_focal {
                                this.begin_sidebar_rename(rename_id.clone(), window, cx)
                            } else {
                                this.begin_sidebar_rename_for_runtime(
                                    rename_menu_rt_id.clone(),
                                    rename_id.clone(),
                                    window,
                                    cx,
                                )
                            }
                        });
                    }),
            );
        }
        if is_focal {
            menu = menu.item(
                PopupMenuItem::new(fork_label.clone())
                    .icon(sidebar_icon("icons/vibex/git-branch.svg"))
                    .disabled(fork_disabled)
                    .on_click(move |_, window, cx| {
                        let _ = fork_entity.update(cx, |this, cx| match fork_targets.clone() {
                            Some(session_ids) => this.fork_sessions_at(&session_ids, window, cx),
                            None => this.fork_session_at(
                                fork_id.clone(),
                                ForkAgentSessionRequest::AT_TIP,
                                window,
                                cx,
                            ),
                        });
                    }),
            );
        }
        menu.item(
            PopupMenuItem::new(archive_label.clone())
                .icon(sidebar_icon("icons/vibex/package.svg"))
                .disabled(!editable || archive_pending)
                .on_click(move |_, _, cx| {
                    let _ = archive_entity.update(cx, |this, cx| {
                        if is_focal {
                            match archive_targets.clone() {
                                Some(session_ids) => this.archive_sessions(session_ids, cx),
                                None => this.archive_session(archive_id.clone(), cx),
                            }
                        } else {
                            this.archive_session_for_runtime(
                                &archive_menu_rt_id,
                                archive_id.clone(),
                                cx,
                            )
                        }
                    });
                }),
        )
        .item(
            PopupMenuItem::new(delete_label.clone())
                .icon(sidebar_icon("icons/vibex/trash-2.svg"))
                .disabled(!editable || session_deletion_pending)
                .on_click(move |_, window, cx| {
                    let _ = delete_entity.update(cx, |this, cx| {
                        if is_focal {
                            match delete_targets.clone() {
                                Some(session_ids) => {
                                    this.confirm_delete_sessions(session_ids, window, cx)
                                }
                                None => this.confirm_delete_session(delete_id.clone(), window, cx),
                            }
                        } else {
                            this.confirm_delete_session_for_runtime(
                                delete_menu_rt_id.clone(),
                                delete_id.clone(),
                                window,
                                cx,
                            )
                        }
                    });
                }),
        )
    }

    pub(in crate::app) fn render_mirrored_sidebar_bot_session_badge(
        &self,
        rt: &SidebarRuntimeRenderContext,
        session_id: &VibexSessionId,
        cx: &App,
    ) -> Option<AnyElement> {
        if !self.ui_state.bot_sidebar.enabled {
            return None;
        }
        let managed = self
            .sidebar_mirrors
            .get(&rt.runtime_id)?
            .bot_managed_sessions
            .get(session_id)?;
        let (badge_bg, badge_border, bot_accent) =
            inline_tokens::bot_avatar_accent_colors(&managed.bot_avatar, cx);
        let (dot_color, tooltip_text) = match managed.custody_state {
            vibex_core::BotManagedSessionState::Controlled => {
                let template = match managed.origin {
                    vibex_core::BotManagedSessionOrigin::Created => locale::text(
                        "Created & managed by @{bot}",
                        "由 @{bot} 新建 · 托管中",
                        "由 @{bot} 新建 · 託管中",
                    ),
                    vibex_core::BotManagedSessionOrigin::HandedOver => {
                        locale::text("Managed by @{bot}", "由 @{bot} 托管中", "由 @{bot} 託管中")
                    }
                };
                (bot_accent, template.replace("{bot}", &managed.bot_name))
            }
            vibex_core::BotManagedSessionState::PausedByHuman => (
                cx.theme().warning,
                locale::text(
                    "Taken over by you · @{bot} paused",
                    "你已接管 · @{bot} 已暂停",
                    "你已接管 · @{bot} 已暫停",
                )
                .replace("{bot}", &managed.bot_name),
            ),
            vibex_core::BotManagedSessionState::Released => return None,
        };

        Some(
            h_flex()
                .id(rt.scoped_raw_id(format!("sidebar-session-bot-badge-{}", session_id.as_str())))
                .flex_none()
                .items_center()
                .gap(px(3.0))
                .px(px(4.0))
                .py(px(1.5))
                .rounded_full()
                .bg(badge_bg)
                .border_1()
                .border_color(badge_border)
                .tooltip(move |window, cx| Tooltip::new(tooltip_text.clone()).build(window, cx))
                .child(inline_tokens::render_bot_avatar_icon(
                    &managed.bot_avatar,
                    px(13.0),
                    cx,
                ))
                .child(div().size(px(5.0)).rounded_full().bg(dot_color))
                .into_any_element(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn render_runtime_choice_popover(
        &mut self,
        menu_id: String,
        trigger: Button,
        choice_count: usize,
        items: impl FnOnce() -> Vec<RuntimeChoiceMenuItem>,
        default_value: Option<String>,
        geometry: ComposerGeometry,
        max_height: f32,
        // Whether the pane rendering this chip is the focused one. The open
        // flag is shared by every pane's Composer, so only the focused pane may
        // act on it; see `composer_menu_scope_focused`.
        scope_focused: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let menu_open =
            scope_focused && self.runtime_choice_menu_open.as_deref() == Some(menu_id.as_str());
        let menu_placement = composer_runtime_menu_placement(
            geometry.runtime_trigger_bounds,
            self.last_visibility.layout.viewport_height as f32,
            composer_runtime_choice_menu_height(choice_count, max_height),
            max_height,
        );
        let rest_background = runtime_menu_rest_background(cx);
        let highlight_background = runtime_menu_highlight_background(cx);
        let selected_background = runtime_menu_selected_background(cx);
        let selected_shadows = runtime_menu_selected_shadows(cx);
        // A closed menu mounts no rows. Building one element per choice on every
        // frame cost a split one full menu per pane for a surface that is not on
        // screen — the same reason the turn preview rail only mounts its list
        // while it is hovered.
        let rows = if menu_open { items() } else { Vec::new() }
            .into_iter()
            .map(|item| {
                let row_id = format!("{menu_id}:{}", item.id);
                let is_default = default_value.as_deref() == Some(item.id.as_str());
                let background = if item.selected {
                    selected_background
                } else {
                    hover_blend(&row_id, rest_background, highlight_background)
                };
                div()
                    .id(SharedString::from(row_id.clone()))
                    .w_full()
                    .h(px(COMPOSER_RUNTIME_CHOICE_ROW_HEIGHT))
                    .flex_none()
                    .px_2()
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .text_size(type_scale::menu_row())
                    .text_color(cx.theme().foreground)
                    .bg(background)
                    .when(item.selected, |this| this.shadow(selected_shadows.clone()))
                    .on_hover(hover_listener(cx.entity_id(), row_id.clone()))
                    .on_click(cx.listener(move |this, _, window, cx| match &item.action {
                        RuntimeChoiceMenuAction::NewSession(selection) => {
                            this.choose_new_session_runtime(selection.clone(), window, cx)
                        }
                        RuntimeChoiceMenuAction::Feature {
                            target,
                            feature_id,
                            value,
                        } => this.set_runtime_feature_value(*target, feature_id, value.clone(), cx),
                    }))
                    .child(div().min_w_0().flex_1().truncate().child(item.label))
                    .when(is_default, |this| {
                        this.child(runtime_menu_default_badge(cx))
                    })
                    .when(item.selected, |this| {
                        this.child(Icon::new(IconName::Check).size(px(14.0)))
                    })
                    .into_any_element()
            })
            .collect::<Vec<_>>();
        let menu_panel = v_flex()
            .id(format!("{menu_id}-content"))
            .role(Role::ListBox)
            .w(px(208.0))
            .h(px(menu_placement.height))
            .min_h_0()
            // Key the `Scrollable` state explicitly after `overflow_y_scrollbar()` so
            // distinct runtime choice menus do not share one `Location::caller()`
            // scroll handle.
            .overflow_y_scrollbar()
            .id(format!("{menu_id}-scroll"))
            .rounded(px(COMPOSER_RUNTIME_CARD_RADIUS))
            .border_1()
            .border_color(theme::popover_border_color(cx.theme()))
            .bg(cx.theme().popover)
            .p(px(6.0))
            .scroll_gutter()
            .shadow_lg()
            .children(rows);
        let open_menu_id = menu_id.clone();
        let popover = Popover::new(format!("{menu_id}-popover"))
            .anchor(menu_placement.anchor)
            .appearance(false)
            .open(menu_open)
            .on_open_change(cx.listener(move |this, open, _, cx| {
                this.set_runtime_choice_menu_open(open_menu_id.clone(), *open, cx)
            }))
            .trigger(trigger)
            .child(menu_panel)
            // 0.7.0 measures the trigger gap with `offset`; the anchor alone
            // picks the side. The legacy `top`/`bottom` inset would add to it.
            .offset(px(menu_placement.trigger_offset));
        div().flex_none().child(popover).into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn render_new_session_runtime_choice(
        &mut self,
        id: String,
        label: String,
        icon: AnyElement,
        choices: Vec<RuntimeCascadeChoice>,
        selected_value: String,
        default_value: Option<String>,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected_label = choices
            .iter()
            .find(|choice| choice.value == selected_value)
            .map(|choice| choice.label.clone())
            .unwrap_or_else(|| label.to_string());
        let tooltip = format!("{label}: {selected_label}");
        let content = runtime_selector_dropdown_content(icon, selected_label, compact, cx);
        let menu_id = format!("new-session-runtime-choice-{id}");
        let choices_empty = choices.is_empty();
        let trigger = Button::new(format!("new-session-{id}"))
            .xsmall()
            .ghost()
            .h(px(32.0))
            .when(compact, |button| button.compact().w(px(32.0)))
            .when(!compact, |button| button.px_2())
            .tooltip(tooltip)
            .child(content)
            .disabled(choices_empty || self.agent_action_pending);
        let choice_count = choices.len();
        let items_selected_value = selected_value.clone();
        self.render_runtime_choice_popover(
            menu_id,
            trigger,
            choice_count,
            move || {
                choices
                    .into_iter()
                    .map(|choice| RuntimeChoiceMenuItem {
                        selected: choice.value == items_selected_value,
                        id: choice.value,
                        label: choice.label,
                        action: RuntimeChoiceMenuAction::NewSession(choice.selection),
                    })
                    .collect()
            },
            default_value,
            self.new_session_composer_geometry,
            NEW_SESSION_RUNTIME_MENU_MAX_HEIGHT,
            // The new-session home is the only place this Composer renders, so
            // there is no sibling pane to scope it against.
            true,
            cx,
        )
    }

    pub(in crate::app) fn render_runtime_feature(
        &mut self,
        target: RuntimeFeatureTarget,
        feature: SessionRuntimeFeature,
        selection: SessionRuntimeSelection,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let controls_pending = match target {
            RuntimeFeatureTarget::NewSession => self.agent_action_pending,
            RuntimeFeatureTarget::ActiveSession => self.active_runtime_controls_pending(),
        };
        let current = feature.value_for(&selection.config_values);
        let current_value = current
            .as_ref()
            .map(|value| value.value.clone())
            .unwrap_or_default();
        let tooltip = runtime_feature_tooltip(&feature, current.as_ref());
        let feature_icon = || {
            new_session_selector_icon(
                "icons/vibex/zap.svg",
                theme::semantic_color("chart-5", cx.theme().is_dark()),
            )
        };
        let id_prefix = match target {
            RuntimeFeatureTarget::NewSession => "new-session-feature",
            RuntimeFeatureTarget::ActiveSession => "composer-runtime-feature",
        };

        match feature.kind {
            SessionRuntimeFeatureKind::Toggle => {
                let feature_id = feature.id.clone();
                let checked = current_value == "true";
                h_flex()
                    .id(SharedString::from(format!("{id_prefix}-{}", feature.id)))
                    .h(px(32.0))
                    .min_w_0()
                    .flex_none()
                    .gap(px(6.0))
                    .px(px(5.0))
                    .rounded(px(6.0))
                    .when(compact, |this| this.w(px(58.0)).justify_center())
                    .when(!compact, |this| {
                        this.max_w(px(176.0)).child(feature_icon()).child(
                            div()
                                .min_w_0()
                                .max_w(px(88.0))
                                .truncate()
                                .text_xs()
                                .child(feature.label.clone()),
                        )
                    })
                    .child(
                        Switch::new(SharedString::from(format!(
                            "{id_prefix}-{}-toggle",
                            feature.id
                        )))
                        .small()
                        .checked(checked)
                        .disabled(controls_pending)
                        .tooltip(tooltip)
                        .on_click(cx.listener(
                            move |this, enabled: &bool, _, cx| {
                                this.set_runtime_feature_value(
                                    target,
                                    &feature_id,
                                    enabled.to_string(),
                                    cx,
                                )
                            },
                        )),
                    )
                    .into_any_element()
            }
            SessionRuntimeFeatureKind::Select => {
                let values = runtime_feature_values(&feature);
                let selected_label = current
                    .as_ref()
                    .and_then(|current| {
                        values
                            .iter()
                            .find(|value| value.value == current.value)
                            .and_then(|value| value.label.clone())
                            .or_else(|| current.label.clone())
                    })
                    .unwrap_or_else(|| feature.label.clone());
                let content =
                    runtime_selector_dropdown_content(feature_icon(), selected_label, compact, cx);
                let feature_id = feature.id.clone();
                let menu_id = format!("{id_prefix}-{}-choice-menu", feature.id);
                let geometry = match target {
                    RuntimeFeatureTarget::NewSession => self.new_session_composer_geometry,
                    RuntimeFeatureTarget::ActiveSession => self.composer_geometry,
                };
                let menu_max_height = match target {
                    RuntimeFeatureTarget::NewSession => NEW_SESSION_RUNTIME_MENU_MAX_HEIGHT,
                    RuntimeFeatureTarget::ActiveSession => {
                        (self.last_visibility.layout.viewport_height as f32 - 128.0)
                            .clamp(160.0, COMPOSER_RUNTIME_MENU_MAX_HEIGHT)
                    }
                };
                let values_empty = values.is_empty();
                let trigger =
                    Button::new(SharedString::from(format!("{id_prefix}-{}", feature.id)))
                        .xsmall()
                        .ghost()
                        .h(px(32.0))
                        .when(compact, |button| button.compact().w(px(32.0)))
                        .when(!compact, |button| button.px_2())
                        .tooltip(tooltip)
                        .child(content)
                        .disabled(values_empty || controls_pending);
                let choice_count = values.len();
                self.render_runtime_choice_popover(
                    menu_id,
                    trigger,
                    choice_count,
                    move || {
                        values
                            .into_iter()
                            .map(|value| RuntimeChoiceMenuItem {
                                selected: value.value == current_value,
                                id: value.value.clone(),
                                label: value.label.unwrap_or_else(|| value.value.clone()),
                                action: RuntimeChoiceMenuAction::Feature {
                                    target,
                                    feature_id: feature_id.clone(),
                                    value: value.value,
                                },
                            })
                            .collect()
                    },
                    None,
                    geometry,
                    menu_max_height,
                    match target {
                        RuntimeFeatureTarget::NewSession => true,
                        RuntimeFeatureTarget::ActiveSession => self.composer_menu_scope_focused(),
                    },
                    cx,
                )
            }
            SessionRuntimeFeatureKind::String => {
                let selected_label = current
                    .as_ref()
                    .and_then(|value| value.label.clone())
                    .unwrap_or_else(|| {
                        current
                            .as_ref()
                            .map(|value| value.value.clone())
                            .filter(|value| !value.is_empty())
                            .unwrap_or_else(|| feature.label.clone())
                    });
                let content = if compact {
                    div()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(feature_icon())
                        .into_any_element()
                } else {
                    h_flex()
                        .size_full()
                        .min_w_0()
                        .gap(px(6.0))
                        .child(feature_icon())
                        .child(div().min_w_0().flex_1().truncate().child(selected_label))
                        .into_any_element()
                };
                Button::new(SharedString::from(format!("{id_prefix}-{}", feature.id)))
                    .xsmall()
                    .ghost()
                    .h(px(32.0))
                    .when(compact, |button| button.compact().w(px(32.0)))
                    .when(!compact, |button| button.w(px(112.0)).px_2())
                    .tooltip(tooltip)
                    .child(content)
                    .disabled(controls_pending)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.prompt_runtime_feature_value(target, feature.clone(), window, cx)
                    }))
                    .into_any_element()
            }
        }
    }

    pub(in crate::app) fn render_runtime_authentication_menu(
        &mut self,
        agent_id: AgentId,
        auth_source: RuntimeAuthSource,
        new_session: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = self
            .runtime_authentication_menu
            .as_ref()
            .filter(|state| state.agent_id == agent_id && state.auth_source == auth_source)
            .cloned();
        let loading = state.as_ref().is_none_or(|state| state.loading);
        let pending = state.as_ref().is_some_and(|state| state.pending);
        let source_label = self
            .runtime_catalog
            .as_ref()
            .map(|catalog| runtime_auth_source_label(catalog, &auth_source))
            .unwrap_or_else(|| runtime_auth_source_kind_label(auth_source.kind()));
        let back_agent_id = agent_id.clone();
        let supports_logout = state
            .as_ref()
            .and_then(|state| state.catalog.as_ref())
            .is_some_and(|catalog| catalog.supports_logout);
        let methods = state
            .as_ref()
            .and_then(|state| state.catalog.as_ref())
            .map(|catalog| {
                catalog
                    .methods
                    .iter()
                    .filter(|method| {
                        method.effect != AgentAuthMethodEffect::RequiresProviderProfile
                            && method.kind != AgentAuthMethodKind::Environment
                    })
                    .cloned()
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let status = state
            .as_ref()
            .and_then(|state| state.context.as_ref())
            .map(|context| match context.status {
                AgentAuthContextStatus::Authenticated => {
                    locale::text("Signed in", "已登录", "已登入")
                }
                AgentAuthContextStatus::AuthenticationRequired => {
                    locale::text("Sign-in required", "需要登录", "需要登入")
                }
                AgentAuthContextStatus::Verifying => {
                    locale::text("Verifying", "正在验证", "正在驗證")
                }
                AgentAuthContextStatus::Unavailable => {
                    locale::text("Temporarily unavailable", "暂不可用", "暫不可用")
                }
                AgentAuthContextStatus::Unverified => {
                    locale::text("Not verified", "尚未验证", "尚未驗證")
                }
            })
            .unwrap_or_else(|| locale::text("Loading", "正在读取", "正在讀取"));
        let rows = methods
            .into_iter()
            .map(|method| {
                let method_id = method.id.clone();
                let managed = method.kind == AgentAuthMethodKind::Terminal; // An `Agent` method is only actionable when the Agent owns a
                // credential store it can rewrite; otherwise the row explains
                // that the credential lives outside Vibex instead of offering a
                // sign-in that cannot change anything.
                let drivable = crate::management::agent_auth_method_is_drivable(
                    &agent_id,
                    supports_logout,
                    &method,
                );
                Button::new(format!("runtime-auth-method:{}", method.id))
                    .small()
                    .ghost()
                    .w_full()
                    .h(px(RUNTIME_AUTH_METHOD_ROW_HEIGHT))
                    .flex_none()
                    .px_2()
                    .justify_start()
                    .disabled(pending || !drivable)
                    .child(
                        h_flex()
                            .size_full()
                            .min_w_0()
                            .gap_2()
                            .child(Icon::new(IconName::ExternalLink).size(px(15.0)))
                            .child(
                                v_flex()
                                    .min_w_0()
                                    .flex_1()
                                    .child(div().truncate().text_sm().child(method.name))
                                    .when_some(method.description, |this, description| {
                                        this.child(
                                            div()
                                                .truncate()
                                                .text_xs()
                                                .text_color(cx.theme().muted_foreground)
                                                .child(description),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(if !drivable {
                                        locale::text("External", "外部配置", "外部設定")
                                    } else if managed {
                                        locale::text("Manage", "管理", "管理")
                                    } else {
                                        locale::text("Sign in", "登录", "登入")
                                    }),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.authenticate_runtime_auth_method(method_id.clone(), cx)
                    }))
            })
            .collect::<Vec<_>>();
        let error = state.as_ref().and_then(|state| state.error.clone());
        let manage_agent_id = agent_id.clone();
        let retry_available = state
            .as_ref()
            .and_then(|state| state.context.as_ref())
            .is_some();
        v_flex()
            .h_full()
            .min_h_0()
            .child(
                Button::new("runtime-auth-back")
                    .small()
                    .ghost()
                    .w_full()
                    .h(px(32.0))
                    .flex_none()
                    .px_2()
                    .justify_start()
                    .text_color(cx.theme().muted_foreground)
                    .icon(Icon::new(IconName::ArrowLeft).size(px(14.0)))
                    .label(source_label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if new_session {
                            this.navigate_new_session_runtime_menu(
                                ComposerRuntimeMenuView::AuthSource,
                                None,
                                cx,
                            );
                        } else {
                            this.navigate_composer_runtime_menu(
                                ComposerRuntimeMenuView::AuthSource,
                                Some(back_agent_id.clone()),
                                None,
                                cx,
                            );
                        }
                    })),
            )
            .child(
                h_flex()
                    .h(px(34.0))
                    .flex_none()
                    .px_2()
                    .gap_2()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .when(loading || pending, |this| {
                        this.child(Spinner::new().xsmall())
                    })
                    .child(status),
            )
            .when_some(error, |this, error| {
                this.child(
                    div()
                        .flex_none()
                        .px_2()
                        .pb_2()
                        .text_xs()
                        .text_color(cx.theme().danger)
                        .child(error),
                )
            })
            .child(
                v_flex()
                    .min_h_0()
                    .flex_1()
                    .overflow_y_scrollbar()
                    .scroll_gutter()
                    .when(loading && rows.is_empty(), |this| {
                        // Two sequential ACP calls report the methods, and the
                        // rows region is otherwise suppressed while they run,
                        // leaving the panel blank under its spinner. Stand in on
                        // the rows' own pitch. `verify` keeps `catalog` under
                        // `pending`, so only a real load reaches this.
                        this.children((0..RUNTIME_AUTH_METHOD_LOADING_ROWS).map(|_| {
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .h(px(RUNTIME_AUTH_METHOD_ROW_HEIGHT))
                                .flex_none()
                                .items_center()
                                .gap_2()
                                .px_2()
                                .child(skeleton::skeleton_bar(15.0, 0.06, cx))
                                .child(
                                    v_flex()
                                        .min_w_0()
                                        .flex_1()
                                        .gap_1()
                                        .child(skeleton::skeleton_bar(12.0, 0.52, cx))
                                        .child(skeleton::skeleton_bar(10.0, 0.72, cx)),
                                )
                        }))
                    })
                    .when(!loading && rows.is_empty(), |this| {
                        this.child(
                            div()
                                .px_3()
                                .py_2()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(locale::text(
                                    "No interactive sign-in method reported",
                                    "Agent 未上报交互式登录方式",
                                    "Agent 未回報互動式登入方式",
                                )),
                        )
                    })
                    .children(rows),
            )
            .child(
                h_flex()
                    .flex_none()
                    .justify_start()
                    .gap_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .p_2()
                    .when(retry_available, |this| {
                        this.child(
                            Button::new("runtime-auth-verify")
                                .small()
                                .secondary()
                                .label(locale::text("Verify", "验证", "驗證"))
                                .loading(pending)
                                .disabled(pending)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.verify_runtime_authentication_menu(cx)
                                })),
                        )
                    })
                    .child(
                        Button::new("runtime-auth-manage")
                            .small()
                            .secondary()
                            .label(locale::text("Manage login", "管理登录", "管理登入"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_agent_auth_management(manage_agent_id.clone(), cx)
                            })),
                    ),
            )
            .into_any_element()
    }

    pub(in crate::app) fn handle_runtime_provider_model_nav(
        &mut self,
        nav: RuntimeProviderNav,
        context: &RuntimeProviderNavContext,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let RuntimeProviderNavContext {
            agent_id,
            catalog,
            selected,
            preferred,
            search,
            new_session,
        } = context;
        let new_session = *new_session;
        if !search.read(cx).focus_handle(cx).is_focused(window) {
            return;
        }

        if nav == RuntimeProviderNav::Dismiss {
            if new_session {
                self.set_new_session_runtime_menu_open(false, window, cx);
            } else {
                self.set_composer_runtime_menu_open(false, window, cx);
            }
            cx.stop_propagation();
            return;
        }

        let favorites_view = self.runtime_provider_favorites_view;
        let favorites = self.ui_state.composer.favorite_runtime_models.clone();
        let agent_ids = if favorites_view {
            self.runtime_agent_choices()
                .into_iter()
                .map(|agent| agent.id)
                .collect::<Vec<_>>()
        } else {
            vec![agent_id.clone()]
        };
        let query = normalized_session_search_query(search.read(cx).value().as_ref());
        let groups = runtime_provider_groups_for_query(
            catalog,
            &agent_ids,
            &query,
            favorites_view,
            &favorites,
            preferred.as_ref(),
            &self.ui_state.composer.runtime_selections_by_model,
            &self.ui_state.composer.runtime_selection_usage,
            &self.ui_state.composer.route_group_order,
        );
        let searching = !query.trim().is_empty();
        let collapsed = &self.runtime_provider_collapsed_groups;
        let groups = groups
            .into_iter()
            .filter(|group| {
                searching
                    || group.source.kind == RuntimeAuthSourceKind::ModelRoute
                    || !collapsed.contains(&runtime_provider_group_key(group))
            })
            .collect::<Vec<_>>();
        let choices = runtime_provider_group_choices(&groups);
        if choices.is_empty() {
            return;
        }

        let matches_selection = |left: &SessionRuntimeSelection,
                                 right: &SessionRuntimeSelection| {
            runtime_selection_identity_matches(left, right)
        };
        let current_index = self
            .runtime_provider_keyboard_selection
            .as_ref()
            .and_then(|selection| {
                choices
                    .iter()
                    .position(|choice| matches_selection(&choice.selection, selection))
            })
            .or_else(|| {
                selected.as_ref().and_then(|selection| {
                    choices
                        .iter()
                        .position(|choice| matches_selection(&choice.selection, selection))
                })
            });

        match nav {
            RuntimeProviderNav::Previous | RuntimeProviderNav::Next => {
                let delta = if nav == RuntimeProviderNav::Previous {
                    -1
                } else {
                    1
                };
                let index = current_index.map_or_else(
                    || {
                        if delta < 0 { choices.len() - 1 } else { 0 }
                    },
                    |index| wrap_runtime_provider_model_selection(index, delta, choices.len()),
                );
                self.runtime_provider_keyboard_selection = Some(choices[index].selection.clone());
                // Keyboard stepping reveals the newly highlighted row with the
                // minimum scroll, so the menu never jumps around under the
                // user's fingers.
                self.runtime_provider_reveal_selection = Some(choices[index].selection.clone());
                cx.notify();
                cx.stop_propagation();
            }
            RuntimeProviderNav::Apply => {
                let selection = self
                    .runtime_provider_keyboard_selection
                    .clone()
                    .or_else(|| {
                        selected.clone().filter(|selection| {
                            choices
                                .iter()
                                .any(|choice| matches_selection(&choice.selection, selection))
                        })
                    })
                    .unwrap_or_else(|| choices[current_index.unwrap_or(0)].selection.clone());
                if new_session {
                    self.choose_new_session_runtime(selection, window, cx);
                } else {
                    self.choose_runtime_selection(ComposerTarget::Session, selection, window, cx);
                }
                cx.stop_propagation();
            }
            RuntimeProviderNav::Dismiss => {}
        }
    }

    /// Agent logo row at the top of the provider/model layer.
    ///
    /// This row is what collapsed the former two-step Agent → provider/model
    /// cascade into one surface: every enabled Agent is one click away, the
    /// order matches the new-session home selector, the selected Agent is kept
    /// in view, and the row scrolls horizontally so a long Agent list still fits
    /// the fixed menu width.
    /// One square chip in the provider/model header row.
    ///
    /// The chip paints its own wash so hover fades over
    /// [`motion::HOVER_FADE`](crate::motion) instead of snapping, and the
    /// selected chip wears a 2px accent bar sitting on the row's bottom
    /// hairline.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn render_runtime_agent_chip(
        &mut self,
        id: String,
        icon: AnyElement,
        selected: bool,
        locked: bool,
        aria_label: SharedString,
        tooltip: Option<String>,
        action: RuntimeAgentChipAction,
        new_session: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hover_key = id.clone();
        let rest_background = runtime_menu_rest_background(cx);
        let selected_background = runtime_menu_selected_background(cx);
        let background = if selected || locked {
            selected_background
        } else {
            hover_blend(
                &hover_key,
                rest_background,
                runtime_menu_highlight_background(cx),
            )
        };
        let mut chip = div()
            .id(SharedString::from(id))
            .relative()
            .flex_none()
            .size(px(COMPOSER_RUNTIME_AGENT_CHIP_SIZE))
            .rounded(px(8.0))
            .flex()
            .items_center()
            .justify_center()
            .bg(background)
            .aria_label(aria_label)
            .when(locked, |this| this.opacity(0.35))
            .when(!locked, |this| this.cursor_pointer())
            .when(!locked, |this| {
                this.on_hover(hover_listener(cx.entity_id(), hover_key.clone()))
            })
            .child(icon);
        if selected {
            chip = chip.child(
                div()
                    .absolute()
                    .bottom(px(-4.0))
                    .left(px(6.0))
                    .right(px(6.0))
                    .h(px(2.0))
                    .rounded(px(1.0))
                    .bg(cx.theme().primary),
            );
        }
        if let Some(tooltip) = tooltip {
            chip = chip.tooltip(move |window, cx| {
                Tooltip::new(SharedString::from(tooltip.clone())).build(window, cx)
            });
        }
        if !locked {
            chip = chip.on_click(cx.listener(move |this, _, _, cx| match &action {
                RuntimeAgentChipAction::Favorites => {
                    this.toggle_runtime_provider_favorites_view(cx)
                }
                RuntimeAgentChipAction::Agent(agent_id) => {
                    this.choose_runtime_menu_agent(agent_id.clone(), new_session, cx)
                }
            }));
        }
        chip.into_any_element()
    }

    /// Agent logo row at the top of the provider/model layer.
    ///
    /// A leading favorites chip scopes the list to starred models across every
    /// enabled Agent; the Agent chips then scope it to one Agent. This row is
    /// what collapsed the former two-step Agent → provider/model cascade into
    /// one surface: every enabled Agent is one click away, the order matches
    /// the new-session home selector, the selected Agent is kept in view, and
    /// the row scrolls horizontally so a long Agent list still fits the fixed
    /// menu width.
    pub(in crate::app) fn render_runtime_agent_row(
        &mut self,
        catalog: &SessionRuntimeOptionCatalog,
        selected_agent_id: &AgentId,
        new_session: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let choices = self.runtime_agent_choices();
        if choices.is_empty() {
            return div().into_any_element();
        }
        let favorites_view = self.runtime_provider_favorites_view;
        let scroll = self.runtime_agent_row_scroll.clone();
        let workbench = cx.weak_entity();
        let menu_prefix = if new_session {
            "new-session"
        } else {
            "composer"
        };
        let locked = self.runtime_agent_row_locked();
        let rest_text = cx.theme().muted_foreground;
        let active_text = cx.theme().foreground;

        let favorites_icon = Icon::new(if favorites_view {
            IconName::StarFill
        } else {
            IconName::Star
        })
        .size(px(16.0))
        .text_color(if favorites_view {
            active_text
        } else {
            rest_text.opacity(0.75)
        });
        let favorites_id = format!("{menu_prefix}-runtime-agent-favorites");
        let favorites_reveal = workbench.clone();
        let favorites_scroll = scroll.clone();
        let mut chips = vec![
            div()
                .flex_none()
                .on_prepaint(move |bounds, window, cx| {
                    if !favorites_view {
                        return;
                    }
                    let should_reveal = favorites_reveal
                        .update(cx, |this, _| {
                            std::mem::take(&mut this.runtime_agent_row_reveal_pending)
                        })
                        .unwrap_or(false);
                    if should_reveal {
                        scroll_chip_into_view(&favorites_scroll, bounds, window);
                    }
                })
                .child(self.render_runtime_agent_chip(
                    favorites_id,
                    favorites_icon.into_any_element(),
                    favorites_view,
                    locked,
                    SharedString::from(locale::text(
                        "Starred models",
                        "已收藏的模型",
                        "已收藏的模型",
                    )),
                    Some(
                        locale::text("Starred models", "已收藏的模型", "已收藏的模型").to_string(),
                    ),
                    RuntimeAgentChipAction::Favorites,
                    new_session,
                    cx,
                ))
                .into_any_element(),
        ];

        for agent in choices {
            let active = &agent.id == selected_agent_id && !favorites_view;
            let identity = agent_brand_identity(&agent);
            let tooltip = format!(
                "{} · {}",
                agent.label,
                runtime_profile_count_label(
                    runtime_auth_sources_for_agent(catalog, &agent.id).len()
                )
            );
            let aria_label = SharedString::from(agent.label.clone());
            let click_agent_id = agent.id.clone();
            let reveal_workbench = workbench.clone();
            let reveal_scroll = scroll.clone();
            let chip = self.render_runtime_agent_chip(
                format!("{menu_prefix}-runtime-agent:{}", agent.id.as_str()),
                runtime_agent_icon(&identity),
                active,
                locked,
                aria_label,
                Some(tooltip),
                RuntimeAgentChipAction::Agent(click_agent_id),
                new_session,
                cx,
            );
            chips.push(
                div()
                    .flex_none()
                    // Only the selected chip may consume the reveal request;
                    // otherwise the first painted chip would steal it.
                    .on_prepaint(move |bounds, window, cx| {
                        if !active {
                            return;
                        }
                        let should_reveal = reveal_workbench
                            .update(cx, |this, _| {
                                std::mem::take(&mut this.runtime_agent_row_reveal_pending)
                            })
                            .unwrap_or(false);
                        if should_reveal {
                            scroll_chip_into_view(&reveal_scroll, bounds, window);
                        }
                    })
                    .child(chip)
                    .into_any_element(),
            );
        }

        h_flex()
            .id(format!("{menu_prefix}-runtime-agent-row"))
            .w_full()
            .flex_none()
            .h(px(COMPOSER_RUNTIME_AGENT_ROW_HEIGHT))
            .min_w_0()
            .items_center()
            .gap(px(2.0))
            .px(px(6.0))
            .border_b_1()
            .border_color(runtime_menu_hairline(cx))
            // x-only overflow keeps `runtime_agent_row_scroll` as the real
            // scroll driver and lets a plain vertical wheel move the row.
            .overflow_x_scroll()
            .track_scroll(&self.runtime_agent_row_scroll)
            .children(chips)
            .into_any_element()
    }
}
