use super::*;

impl VibexWorkbench {
    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn build_aggregated_runtime_menu(
        mut menu: PopupMenu,
        menu_entity: gpui::WeakEntity<Self>,
        menu_rt_id: String,
        is_local: bool,
        is_online: bool,
        is_conflict: bool,
        can_move_top: bool,
        menu_available_ids: Vec<String>,
        _window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let (editable, has_projects, has_sessions, collapse_restore, batch_for_this_rt, strings) =
            menu_entity
                .read_with(cx, |this, _| {
                    (
                        this.sidebar_runtime_is_editable(&menu_rt_id),
                        this.sidebar_runtime_has_projects(&menu_rt_id),
                        this.sidebar_runtime_has_sessions(&menu_rt_id),
                        this.sidebar_collapse_restore_active_for_runtime(&menu_rt_id),
                        this.sidebar_batch_runtime_matches(&menu_rt_id),
                        this.strings(),
                    )
                })
                .unwrap_or((
                    is_online,
                    false,
                    false,
                    false,
                    false,
                    locale::strings(locale::current_locale()),
                ));

        let e1 = menu_entity.clone();
        let r1 = menu_rt_id.clone();
        menu = menu.item(
            PopupMenuItem::new(locale::text(
                "New session on this instance",
                "在此实例新建会话",
                "在此執行個體新建會話",
            ))
            .icon(IconName::Plus)
            .disabled(!editable)
            .on_click(move |_, window, cx| {
                let _ = e1.update(cx, |this, cx| {
                    this.open_new_session_on_runtime(r1.clone(), window, cx);
                });
            }),
        );
        let project_entity = menu_entity.clone();
        let project_rt_id = menu_rt_id.clone();
        menu = menu.item(
            PopupMenuItem::new(locale::text(
                "New project on this instance",
                "在此实例新建项目",
                "在此執行個體新建專案",
            ))
            .icon(IconName::FolderOpen)
            .disabled(!editable)
            .on_click(move |_, window, cx| {
                let _ = project_entity.update(cx, |this, cx| {
                    this.open_new_project_on_runtime(project_rt_id.clone(), window, cx);
                });
            }),
        );
        let folder_entity = menu_entity.clone();
        let folder_rt_id = menu_rt_id.clone();
        menu = menu.item(
            PopupMenuItem::new(locale::text("New Folder", "新建文件夹", "新建資料夾"))
                .icon(sidebar_icon("icons/vibex/folder-plus.svg"))
                .disabled(!editable || batch_for_this_rt)
                .on_click(move |_, window, cx| {
                    let _ = folder_entity.update(cx, |this, cx| {
                        this.create_sidebar_folder_for_runtime(
                            &folder_rt_id,
                            None,
                            None,
                            None,
                            window,
                            cx,
                        );
                    });
                }),
        );
        let collapse_entity = menu_entity.clone();
        let collapse_rt_id = menu_rt_id.clone();
        menu = menu.item(
            PopupMenuItem::new(if collapse_restore {
                strings.sidebar_restore
            } else {
                strings.sidebar_collapse_all
            })
            .icon(if collapse_restore {
                sidebar_icon("icons/vibex/chevrons-left-right.svg")
            } else {
                sidebar_icon("icons/vibex/chevrons-right-left.svg")
            })
            .disabled(!has_projects)
            .on_click(move |_, _, cx| {
                let _ = collapse_entity.update(cx, |this, cx| {
                    this.toggle_collapse_all_projects_for_runtime(&collapse_rt_id, cx);
                });
            }),
        );
        let batch_entity = menu_entity.clone();
        let batch_rt_id = menu_rt_id.clone();
        menu = menu
            .item(
                PopupMenuItem::new(if batch_for_this_rt {
                    strings.sidebar_exit_batch
                } else {
                    strings.sidebar_batch
                })
                .icon(sidebar_icon("icons/vibex/list-checks.svg"))
                .checked(batch_for_this_rt)
                .disabled(!batch_for_this_rt && (!editable || !has_sessions))
                .on_click(move |_, _, cx| {
                    let _ = batch_entity.update(cx, |this, cx| {
                        this.toggle_sidebar_batch_mode_for_runtime(&batch_rt_id, cx);
                    });
                }),
            )
            .separator();
        let e2 = menu_entity.clone();
        let r2 = menu_rt_id.clone();
        menu = menu.item(
            PopupMenuItem::new(locale::text(
                "Focus this instance",
                "仅看此实例",
                "僅看此執行個體",
            ))
            .icon(IconName::Eye)
            .on_click(move |_, _, cx| {
                let _ = e2.update(cx, |this, cx| {
                    this.select_single_runtime_scope(r2.clone(), cx);
                });
            }),
        );
        let e3 = menu_entity.clone();
        let r3 = menu_rt_id.clone();
        menu = menu.item(
            PopupMenuItem::new(locale::text("Instance details", "实例详情", "執行個體詳情"))
                .icon(IconName::Settings)
                .on_click(move |_, _, cx| {
                    let _ = e3.update(cx, |this, cx| {
                        this.open_runtime_manager(cx);
                        this.open_runtime_detail(r3.clone(), cx);
                    });
                }),
        );
        if !is_local {
            let e4 = menu_entity.clone();
            let r4 = menu_rt_id.clone();
            if !is_online || is_conflict {
                menu = menu.item(
                    PopupMenuItem::new(locale::text("Reconnect", "重新连接", "重新連線")).on_click(
                        move |_, _, cx| {
                            let _ = e4.update(cx, |this, cx| {
                                this.reconnect_pooled_runtime(r4.clone(), cx);
                            });
                        },
                    ),
                );
            } else {
                menu = menu.item(
                    PopupMenuItem::new(locale::text("Disconnect", "断开连接", "中斷連線"))
                        .on_click(move |_, _, cx| {
                            let _ = e4.update(cx, |this, cx| {
                                this.disconnect_pooled_runtime(r4.clone(), cx);
                            });
                        }),
                );
            }
        }
        if can_move_top {
            let e5 = menu_entity.clone();
            let r5 = menu_rt_id.clone();
            let avail = menu_available_ids.clone();
            menu = menu.item(
                PopupMenuItem::new(locale::text("Move to top", "置顶此实例", "置頂此執行個體"))
                    .on_click(move |_, _, cx| {
                        let _ = e5.update(cx, |this, cx| {
                            this.ui_state.sidebar.move_runtime_to_front(&r5, &avail);
                            this.queue_ui_state();
                            cx.notify();
                        });
                    }),
            );
        }
        menu
    }

    /// Renders the pinned horizontal instance switcher tab strip used by
    /// `SidebarMultiInstanceLayout::Tabs`. Supports smooth mouse-wheel
    /// horizontal scrolling via `.overflow_x_scroll().track_scroll(...)` and
    /// drag-and-drop reordering of instance tabs.
    pub(in crate::app) fn render_aggregated_instance_tabs(
        &mut self,
        sections: &[crate::sidebar_aggregate::AggregatedRuntimeSection],
        selected_tab_id: &str,
        _active_id: &str,
        available_ids: &[String],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_dark = cx.theme().is_dark();
        let weak_self = cx.entity().downgrade();
        let can_reorder = sections.len() > 1;
        let visible_ids: Vec<String> = sections
            .iter()
            .map(|section| section.runtime_id.clone())
            .collect();
        let frosted_glass =
            self.ui_state.appearance.sidebar_frosted_glass || theme::wallpaper_backdrop_active();
        let active_bg = if frosted_glass {
            theme::sidebar_frosted_control_surface(is_dark)
        } else if is_dark {
            crate::motion::mix(cx.theme().sidebar, cx.theme().foreground, 0.10)
        } else {
            cx.theme().background
        };
        let active_border = if frosted_glass {
            theme::sidebar_frosted_control_border(is_dark)
        } else {
            cx.theme().border.opacity(if is_dark { 0.85 } else { 0.90 })
        };
        let strip_available_ids = available_ids.to_vec();

        let left_pad = self.sidebar_inner_left_pad();
        let mut strip = h_flex()
            .id("sidebar-instance-tabs-strip")
            .w_full()
            .flex_none()
            .min_w_0()
            .items_center()
            .gap_1p5()
            .mt_2()
            .pl(left_pad)
            .pr_4()
            .pt_2()
            .pb_0p5()
            .border_t_1()
            .border_color(cx.theme().sidebar_border.opacity(0.45))
            .overflow_x_scroll()
            .track_scroll(&self.sidebar_instance_tabs_scroll)
            .when(can_reorder, |this| {
                this.on_drag_move(cx.listener(
                    |this, event: &DragMoveEvent<SidebarRuntimeSectionDrag>, _, cx| {
                        if !event.bounds.contains(&event.event.position)
                            && this.sidebar_runtime_drop_target.is_some()
                        {
                            this.sidebar_runtime_drop_target = None;
                            cx.notify();
                        }
                    },
                ))
                .on_drop(cx.listener(
                    move |this, drag: &SidebarRuntimeSectionDrag, _, cx| {
                        this.finish_sidebar_runtime_drag(
                            &drag.runtime_id,
                            &strip_available_ids,
                            None,
                            cx,
                        );
                        cx.stop_propagation();
                    },
                ))
            });

        for (idx, section) in sections.iter().enumerate() {
            let rt_id = section.runtime_id.clone();
            let is_selected = rt_id == selected_tab_id;
            let is_local = section.is_local;
            let is_online = section.is_online;
            let is_conflict = section.needs_attention_home_conflict;
            let can_move_top = idx > 0;
            let is_dragging_self = cx.has_active_drag()
                && self.sidebar_runtime_dragging_id.as_deref() == Some(rt_id.as_str());
            let drop_after = cx
                .has_active_drag()
                .then_some(self.sidebar_runtime_drop_target.as_ref())
                .flatten()
                .filter(|target| target.runtime_id == rt_id)
                .map(|target| target.after);
            let runtime_state = if is_local {
                self.runtime_state(RuntimeTarget::Local)
            } else {
                self.runtime_state(RuntimeTarget::Remote(&rt_id))
            };
            let status_dot_color = aggregated_instance_tab_abnormal_state(
                runtime_state,
                is_online,
                section.is_connecting,
                is_conflict,
            )
            .map(|abnormal| runtime_state_color(abnormal, cx));

            let drag_payload = SidebarRuntimeSectionDrag {
                runtime_id: rt_id.clone(),
                label: SharedString::from(section.display_name.clone()),
                os_kind: section.os_kind,
                is_local,
                is_online,
            };
            let drag_entity = weak_self.clone();
            let move_rt_id = rt_id.clone();
            let move_visible_ids = visible_ids.clone();
            let drop_rt_id = rt_id.clone();
            let drop_visible_ids = visible_ids.clone();
            let drop_available_ids = available_ids.to_vec();
            let click_rt_id = rt_id.clone();
            let ctx_entity = weak_self.clone();
            let ctx_rt_id = rt_id.clone();
            let ctx_avail = available_ids.to_vec();

            let unselected_unread_count = if is_selected {
                0
            } else {
                let projects_unread = self.projects_unread_count_for_runtime(&rt_id);
                let bots_unread = if self.ui_state.bot_sidebar.enabled
                    && self.ui_state.bot_sidebar.show_unread_badge
                {
                    self.bots_unread_count_for_runtime(&rt_id)
                } else {
                    0
                };
                projects_unread.saturating_add(bots_unread)
            };

            let chip = h_flex()
                .id(scoped_element_id("agg-tab", &rt_id, "chip"))
                .anchor_scroll(
                    is_selected.then(|| self.sidebar_selected_instance_tab_anchor.clone()),
                )
                .relative()
                .flex_none()
                .h(px(28.0))
                .items_center()
                .gap_1p5()
                .px_2p5()
                .rounded(px(7.0))
                .border_1()
                .border_color(if drop_after.is_some() {
                    cx.theme().drag_border.opacity(0.55)
                } else if is_selected {
                    active_border
                } else {
                    cx.theme().transparent
                })
                .bg(if is_selected {
                    active_bg
                } else {
                    cx.theme().transparent
                })
                .when(is_dragging_self, |this| this.opacity(0.45))
                .hover(move |s| {
                    if is_selected {
                        s.bg(active_bg)
                    } else {
                        s.bg(theme::hover_wash(is_dark))
                    }
                })
                .cursor_pointer()
                .when(can_reorder, |this| {
                    this.on_drag(drag_payload, move |drag, _, _, cx| {
                        cx.stop_propagation();
                        let _ = drag_entity.update(cx, |this, cx| {
                            this.start_sidebar_runtime_drag(&drag.runtime_id, cx);
                        });
                        cx.new(|_| drag.clone())
                    })
                    .on_drag_move(cx.listener(
                        move |this, event: &DragMoveEvent<SidebarRuntimeSectionDrag>, _, cx| {
                            if !event.bounds.contains(&event.event.position) {
                                return;
                            }
                            cx.stop_propagation();
                            let drag = event.drag(cx);
                            let next = resolve_runtime_drop_target(
                                &move_visible_ids,
                                &drag.runtime_id,
                                &move_rt_id,
                                event.event.position.x >= event.bounds.center().x,
                                true,
                            );
                            this.update_sidebar_runtime_drop_target(next, cx);
                        },
                    ))
                    .on_drop(cx.listener(
                        move |this, drag: &SidebarRuntimeSectionDrag, _, cx| {
                            let fallback = resolve_runtime_drop_target(
                                &drop_visible_ids,
                                &drag.runtime_id,
                                &drop_rt_id,
                                true,
                                true,
                            );
                            this.finish_sidebar_runtime_drag(
                                &drag.runtime_id,
                                &drop_available_ids,
                                fallback,
                                cx,
                            );
                            cx.stop_propagation();
                        },
                    ))
                })
                .when_some(drop_after, |this, after| {
                    this.child(
                        div()
                            .absolute()
                            .top_1()
                            .bottom_1()
                            .w(px(2.0))
                            .rounded_full()
                            .bg(cx.theme().drag_border)
                            .map(|line| if after { line.right_0() } else { line.left_0() }),
                    )
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.select_sidebar_instance_tab(&click_rt_id, true, cx);
                }))
                .context_menu(move |menu, window, cx| {
                    Self::build_aggregated_runtime_menu(
                        menu,
                        ctx_entity.clone(),
                        ctx_rt_id.clone(),
                        is_local,
                        is_online,
                        is_conflict,
                        can_move_top,
                        ctx_avail.clone(),
                        window,
                        cx,
                    )
                })
                .when_some(status_dot_color, |this, dot_color| {
                    this.child(div().flex_none().size(px(6.0)).rounded_full().bg(dot_color))
                })
                .child(Self::render_aggregated_runtime_os_icon(
                    section.os_kind,
                    is_local,
                    is_online,
                    cx,
                ))
                .child(
                    div()
                        .max_w(px(120.0))
                        .truncate()
                        .text_xs()
                        .when(is_selected, |this| this.font_semibold())
                        .when(!is_selected, |this| this.font_medium())
                        .text_color(if is_selected {
                            cx.theme().sidebar_foreground
                        } else if is_online {
                            cx.theme().sidebar_foreground.opacity(0.70)
                        } else {
                            cx.theme().sidebar_foreground.opacity(0.48)
                        })
                        .child(section.display_name.clone()),
                )
                .when(section.attention_count > 0, |this| {
                    this.child(
                        div()
                            .flex_none()
                            .px_1()
                            .rounded_full()
                            .bg(cx.theme().warning.opacity(0.18))
                            .text_size(px(10.0))
                            .font_semibold()
                            .font_features(tabular_numerals())
                            .text_color(cx.theme().warning)
                            .child(section.attention_count.to_string()),
                    )
                })
                .when(unselected_unread_count > 0, |this| {
                    let count_label = if unselected_unread_count > 99 {
                        "99+".to_string()
                    } else {
                        unselected_unread_count.to_string()
                    };
                    this.child(
                        div()
                            .flex_none()
                            .min_w(px(16.0))
                            .h(px(16.0))
                            .px(px(4.5))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(cx
                                .theme()
                                .success
                                .opacity(if is_dark { 0.18 } else { 0.15 }))
                            .text_size(px(10.0))
                            .font_semibold()
                            .font_features(tabular_numerals())
                            .text_color(cx.theme().success)
                            .child(count_label),
                    )
                });

            strip = strip.child(chip);
        }

        if can_reorder && let Some(last_rt_id) = visible_ids.last().cloned() {
            let trailing_move_visible_ids = visible_ids.clone();
            let trailing_move_last_rt_id = last_rt_id.clone();
            let trailing_drop_visible_ids = visible_ids;
            let trailing_drop_last_rt_id = last_rt_id;
            let trailing_drop_available_ids = available_ids.to_vec();
            strip = strip.child(
                div()
                    .id("agg-tab-trailing-drop")
                    .flex_1()
                    .min_w(px(12.0))
                    .h(px(28.0))
                    .on_drag_move(cx.listener(
                        move |this, event: &DragMoveEvent<SidebarRuntimeSectionDrag>, _, cx| {
                            if !event.bounds.contains(&event.event.position) {
                                return;
                            }
                            cx.stop_propagation();
                            let drag = event.drag(cx);
                            let next = resolve_runtime_drop_target(
                                &trailing_move_visible_ids,
                                &drag.runtime_id,
                                &trailing_move_last_rt_id,
                                true,
                                false,
                            );
                            this.update_sidebar_runtime_drop_target(next, cx);
                        },
                    ))
                    .on_drop(
                        cx.listener(move |this, drag: &SidebarRuntimeSectionDrag, _, cx| {
                            let fallback = resolve_runtime_drop_target(
                                &trailing_drop_visible_ids,
                                &drag.runtime_id,
                                &trailing_drop_last_rt_id,
                                true,
                                false,
                            );
                            this.finish_sidebar_runtime_drag(
                                &drag.runtime_id,
                                &trailing_drop_available_ids,
                                fallback,
                                cx,
                            );
                            cx.stop_propagation();
                        }),
                    ),
            );
        }

        strip.into_any_element()
    }

    /// Renders the body of one instance in aggregated mode:
    /// - Focal instance reuses `render_sidebar_root_children` directly for 100%
    ///   single-instance visual and interactive parity.
    /// - Non-focal instances render their full mirrored organization tree
    ///   (root folders, colored project logos, count pills, project folders with
    ///   vertical guide lines, session groups with avatar stacks, pinned/timed
    ///   session rows, and active sidebar filters).
    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn render_aggregated_instance_body(
        &mut self,
        section: &crate::sidebar_aggregate::AggregatedRuntimeSection,
        is_focal: bool,
        groups: &Rc<Vec<SidebarProjectProjection>>,
        selected_workspace_id: Option<String>,
        reorder_enabled: bool,
        strings: &'static Strings,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut body: Vec<AnyElement> = Vec::new();
        let rt_id = section.runtime_id.clone();

        if section.needs_attention_home_conflict {
            let conflict_rt_id = rt_id.clone();
            body.push(
                h_flex()
                    .id(scoped_element_id("agg-rt-conflict", &rt_id, "notice"))
                    .w_full()
                    .items_center()
                    .gap_1p5()
                    .px_2p5()
                    .py_1p5()
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .bg(cx.theme().warning.opacity(0.12))
                    .hover(|s| s.bg(cx.theme().warning.opacity(0.18)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.switch_to_runtime(conflict_rt_id.clone(), cx);
                    }))
                    .child(
                        div()
                            .flex_none()
                            .size(px(6.0))
                            .rounded_full()
                            .bg(cx.theme().warning),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(cx.theme().warning)
                            .child(locale::text(
                                "Remote home in use · click to choose",
                                "远端目录正在使用 · 点击选择",
                                "遠端目錄正在使用 · 點擊選擇",
                            )),
                    )
                    .into_any_element(),
            );
        }

        let use_focal_live = is_focal
            && (self.sessions_loaded || self.sidebar_mirrors.get(&section.runtime_id).is_none());
        let editable = use_focal_live || section.is_online;
        let rt = self.sidebar_runtime_render_context(&section.runtime_id, use_focal_live, editable);
        let runtime_groups = if use_focal_live {
            groups.clone()
        } else {
            self.sidebar_filtered_groups_for_runtime(&section.runtime_id)
        };
        let tree_items = self.render_sidebar_root_children(
            &rt,
            &runtime_groups,
            None,
            use_focal_live.then_some(selected_workspace_id).flatten(),
            reorder_enabled && rt.editable,
            strings,
            0,
            cx,
        );

        if tree_items.is_empty() {
            if !section.needs_attention_home_conflict {
                let empty_msg = if self.sidebar_session_filter.narrowed() {
                    strings.sidebar_no_matching_sessions
                } else {
                    locale::text(
                        "No sessions on this instance yet",
                        "此实例上还没有会话",
                        "此執行個體上還沒有會話",
                    )
                };
                body.push(
                    div()
                        .px_2()
                        .py_1()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground.opacity(0.70))
                        .child(empty_msg)
                        .into_any_element(),
                );
            }
        } else if !editable {
            body.push(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap(px(SIDEBAR_PROJECT_GROUP_GAP))
                    .opacity(0.55)
                    .children(tree_items)
                    .into_any_element(),
            );
        } else {
            body.extend(tree_items);
        }

        body
    }

    /// Remote twin of [`Self::attach_event_stream`]: pumps backend events
    /// into the same coalesced signal channel. `Disconnected` maps to a
    /// reconnect note because the transport retries on its own; the pump
    /// exits only when the drain task is dropped with the workbench swap.
    pub(in crate::app) fn attach_remote_event_stream(
        &mut self,
        backend: Arc<WebRemoteBackend>,
        cx: &mut Context<Self>,
    ) {
        struct AbortOnDrop(tokio::task::JoinHandle<()>);
        impl Drop for AbortOnDrop {
            fn drop(&mut self) {
                self.0.abort();
            }
        }

        let (signal_tx, mut signal_rx) = mpsc::channel(RUNTIME_UI_SIGNAL_QUEUE_CAPACITY);
        let agent_streaming_surface_visible = self.agent_streaming_surface_visible.clone();
        let clipboard_bucket = self.clipboard_attachment_bucket();
        let pump_backend = backend.clone();
        let pump_guard = AbortOnDrop(gpui_tokio::Tokio::handle(cx).spawn(async move {
            // This pump drives the overview, the consumer of the catalogue
            // mirror, so a `sidebar` event at a revision it already installed
            // is not passed on. The pooled sidebar pumps subscribe plainly.
            let Ok(mut subscription) = pump_backend.subscribe_session_catalog_consumer() else {
                let _ = signal_tx.send(RuntimeUiSignal::RemoteReconnecting).await;
                return;
            };
            let mut disconnected = false;
            loop {
                match subscription.next().await {
                    Ok(Some(BackendEvent::Disconnected)) => {
                        if !disconnected {
                            disconnected = true;
                            if signal_tx
                                .send(RuntimeUiSignal::RemoteReconnecting)
                                .await
                                .is_err()
                            {
                                return;
                            }
                        }
                        tokio::time::sleep(REMOTE_EVENT_RETRY_DELAY).await;
                    }
                    Ok(Some(event)) => {
                        if disconnected {
                            disconnected = false;
                            if signal_tx
                                .send(RuntimeUiSignal::RemoteReconnected)
                                .await
                                .is_err()
                            {
                                return;
                            }
                        }
                        match event {
                            BackendEvent::Notification(_) => {
                                // Desktop notifications surface from the authoritative
                                // timeline events; no separate push intent is needed.
                            }
                            BackendEvent::RuntimeRenamed(renamed) => {
                                // The authority published a new name for the runtime
                                // this shell is driving, so the runtime list follows it
                                // without a reconnect.
                                if signal_tx
                                    .send(RuntimeUiSignal::RuntimeRenamed(renamed.display_name))
                                    .await
                                    .is_err()
                                {
                                    return;
                                }
                            }
                            BackendEvent::DeviceRenamed(_) => {
                                // A device rename names the device, not the runtime.
                                // This shell's own device name is not a runtime-list
                                // fact, so there is nothing to re-render here.
                            }
                            event => {
                                // A remote authority announces a session another client
                                // created as a sidebar invalidation, never as a session
                                // snapshot. This shell is a remote client when it drives
                                // one, so the same news has to reload the list it draws
                                // — a notification raised from the timeline that follows
                                // is not a row.
                                if backend_event_invalidates_sidebar(&event)
                                    && signal_tx
                                        .send(RuntimeUiSignal::SidebarInvalidated)
                                        .await
                                        .is_err()
                                {
                                    return;
                                }
                                if backend_event_invalidates_git(&event)
                                    && signal_tx
                                        .send(RuntimeUiSignal::GitInvalidated)
                                        .await
                                        .is_err()
                                {
                                    return;
                                }
                                let Some(mut desktop_event) = map_backend_event(event) else {
                                    continue;
                                };
                                if !agent_streaming_surface_visible.load(Ordering::Acquire)
                                    && matches!(&desktop_event, DesktopEvent::Timeline(event) if timeline_live_event_is_streaming_only(event))
                                {
                                    continue;
                                }
                                if let (DesktopEvent::Timeline(timeline_event), Some(bucket)) =
                                    (&mut desktop_event, clipboard_bucket.as_ref())
                                    && timeline_item_has_data_image_attachment(&timeline_event.item)
                                {
                                    let bucket = bucket.clone();
                                    let mut item = timeline_event.item.clone();
                                    if let Ok(materialized) =
                                        tokio::task::spawn_blocking(move || {
                                            materialize_timeline_item_images(
                                                &mut item,
                                                Some(&bucket),
                                            );
                                            item
                                        })
                                        .await
                                    {
                                        timeline_event.item = materialized;
                                    }
                                }
                                if signal_tx
                                    .send(RuntimeUiSignal::Event(Box::new(desktop_event)))
                                    .await
                                    .is_err()
                                {
                                    return;
                                }
                            }
                        }
                    }
                    Ok(None) | Err(_) => {
                        if !disconnected {
                            disconnected = true;
                            if signal_tx
                                .send(RuntimeUiSignal::RemoteReconnecting)
                                .await
                                .is_err()
                            {
                                return;
                            }
                        }
                        tokio::time::sleep(REMOTE_EVENT_RETRY_DELAY).await;
                    }
                }
            }
        }));
        self.event_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let _pump_guard = pump_guard;
                while let Some(signal) = signal_rx.recv().await {
                    let mut signals = vec![signal];
                    if !matches!(signals.first(), Some(RuntimeUiSignal::Shutdown)) {
                        cx.background_executor()
                            .timer(runtime_ui_coalesce_delay(signals.first()))
                            .await;
                    }
                    while signals.len() < RUNTIME_UI_SIGNAL_BATCH_LIMIT {
                        match signal_rx.try_recv() {
                            Ok(signal) => signals.push(signal),
                            Err(_) => break,
                        }
                    }
                    let stopped = entity.update(cx, |this, cx| {
                        let repaint = this.apply_runtime_ui_signals(signals, cx);
                        this.apply_runtime_ui_repaint(repaint, cx);
                        repaint.dirty
                    });
                    if stopped.is_err() {
                        break;
                    }
                }
                drop(signal_rx);
            },
        ));
    }

    /// Applies a rename the runtime published while this shell was driving it.
    ///
    /// The embedded runtime owns the name directly; a remote runtime is
    /// recorded on its registry entry, which is also what a later reconnect
    /// reads back from the handshake.
    pub(in crate::app) fn apply_runtime_rename(
        &mut self,
        display_name: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.remote_client.is_none() {
            let Some(name) = vibex_core::normalize_remote_display_name(display_name) else {
                return false;
            };
            if self.local_runtime_name.as_deref() == Some(name.as_str()) {
                return false;
            }
            self.local_runtime_name = Some(name);
            return true;
        }
        let Some(id) = self
            .remote_client
            .as_ref()
            .map(|client| client.runtime_id.clone())
        else {
            return false;
        };
        let Some(runtime) = self.runtime_registry.remote_mut(&id) else {
            return false;
        };
        // The runtime's own rename replaces a local pet name for the same
        // reason the confirming client clears it: one name, published by the
        // runtime, is what every client shows.
        let cleared = runtime.display_name.take().is_some();
        let named = runtime.observe_server_display_name(display_name);
        if !cleared && !named {
            return false;
        }
        self.persist_runtime_registry(cx);
        true
    }

    pub(in crate::app) fn apply_runtime_ui_signals(
        &mut self,
        signals: Vec<RuntimeUiSignal>,
        cx: &mut Context<Self>,
    ) -> RuntimeUiRepaint {
        let mut repaint = RuntimeUiRepaint::none();
        let mut timeline_events = Vec::new();
        // Attachment updates are published for every ACP message — far more
        // often than the token usage they carry actually changes. They are not
        // a batch barrier: collapsing them per session and applying them at the
        // tail lets the 16 ms timeline coalescing window do its job instead of
        // flushing a one-event batch per chunk. `SessionUpdated`,
        // `RuntimeSelection`, `Lagged`, `Shutdown` keep their barrier
        // semantics because the timeline's relative order matters to them.
        let mut attachment_sessions: Vec<VibexSessionId> = Vec::new();
        for signal in signals {
            match signal {
                RuntimeUiSignal::Event(event) => match *event {
                    DesktopEvent::Timeline(event) => timeline_events.push(event),
                    DesktopEvent::Runtime(event) => {
                        if !attachment_sessions.contains(&event.session_id) {
                            attachment_sessions.push(event.session_id);
                        }
                    }
                    event => {
                        if !timeline_events.is_empty() {
                            repaint.merge(self.apply_live_timeline_batch(
                                std::mem::take(&mut timeline_events),
                                cx,
                            ));
                        }
                        repaint.merge(RuntimeUiRepaint::from_bool(
                            self.apply_desktop_event(event, cx),
                        ));
                    }
                },
                RuntimeUiSignal::Shutdown => {
                    if !timeline_events.is_empty() {
                        repaint.merge(
                            self.apply_live_timeline_batch(
                                std::mem::take(&mut timeline_events),
                                cx,
                            ),
                        );
                    }
                    self.runtime_note = Some("Runtime stopped".to_string());
                    repaint.merge(RuntimeUiRepaint::shell());
                }
                RuntimeUiSignal::RemoteReconnecting => {
                    if !timeline_events.is_empty() {
                        repaint.merge(
                            self.apply_live_timeline_batch(
                                std::mem::take(&mut timeline_events),
                                cx,
                            ),
                        );
                    }
                    self.runtime_note = Some(
                        locale::text(
                            "Remote runtime connection lost; reconnecting…",
                            "远程运行时连接已断开，正在重连…",
                            "遠端執行階段連線已中斷，正在重新連線…",
                        )
                        .to_string(),
                    );
                    self.sync_connections_live_status(cx);
                    repaint.merge(RuntimeUiRepaint::shell());
                }
                RuntimeUiSignal::RemoteReconnected => {
                    if !timeline_events.is_empty() {
                        repaint.merge(
                            self.apply_live_timeline_batch(
                                std::mem::take(&mut timeline_events),
                                cx,
                            ),
                        );
                    }
                    self.runtime_note =
                        Some(if let Some(attached) = self.local_attached.as_ref() {
                            format!(
                                "{} · {}",
                                locale::text("Attached locally", "已本地附着", "已本機附著"),
                                home_owner_kind_display_label(Some(attached.owner_kind.as_str())),
                            )
                        } else {
                            locale::text(
                                "Driving a remote runtime",
                                "正在驱动远程运行时",
                                "正在驅動遠端執行階段",
                            )
                            .to_string()
                        });
                    self.sync_connections_live_status(cx);
                    self.request_agent_overview_refresh(AgentOverviewTrigger::Reconnected, cx);
                    self.refresh_bots_snapshot(cx);
                    self.start_bot_event_stream(cx);
                    repaint.merge(RuntimeUiRepaint::shell());
                }
                RuntimeUiSignal::RuntimeRenamed(display_name) => {
                    if !timeline_events.is_empty() {
                        repaint.merge(
                            self.apply_live_timeline_batch(
                                std::mem::take(&mut timeline_events),
                                cx,
                            ),
                        );
                    }
                    repaint.merge(RuntimeUiRepaint::from_bool(
                        self.apply_runtime_rename(&display_name, cx),
                    ));
                }
                RuntimeUiSignal::SidebarInvalidated => {
                    if !timeline_events.is_empty() {
                        repaint.merge(
                            self.apply_live_timeline_batch(
                                std::mem::take(&mut timeline_events),
                                cx,
                            ),
                        );
                    }
                    // The invalidation is the whole message: it does not say
                    // which row changed, and it is the only notice a creation
                    // gets, so the authoritative list is re-read rather than
                    // patched. The authority publishes one per session update,
                    // up to four a second while Agents work, so the re-read is
                    // coalesced: the pass in flight finishes and at most one
                    // follow-up runs behind it. Requesting that async pass
                    // mutates no visible chrome synchronously, so do not force
                    // a full-shell rebuild before the read returns.
                    self.request_agent_overview_refresh(AgentOverviewTrigger::Invalidated, cx);
                }
                RuntimeUiSignal::GitInvalidated => {
                    // Names no workspace, so every context is re-read, on the
                    // same paced path an overview uses.
                    self.invalidate_workspace_contexts(cx);
                    if self.remote_client.is_some() {
                        self.code_workbench.update(cx, |workbench, cx| {
                            workbench.on_remote_workspace_changed(cx)
                        });
                    }
                }
            }
        }
        if !timeline_events.is_empty() {
            repaint.merge(self.apply_live_timeline_batch(timeline_events, cx));
        }
        for session_id in attachment_sessions {
            repaint.merge(RuntimeUiRepaint::from_bool(
                self.refresh_agent_token_usage(&session_id, cx),
            ));
        }
        self.schedule_composer_queue_flush(cx);
        repaint
    }

    pub(in crate::app) fn load_agent_configured_catalog(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.agent_catalog_generation = self.agent_catalog_generation.wrapping_add(1);
        let generation = self.agent_catalog_generation;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            // The read asks for disabled rows as well, because the filter this
            // catalogue needs is not the authority's "enabled and installed".
            // A managed Agent that is downloading right now is neither, and it
            // still belongs on the new-session page with the working pulse in
            // place of its mark; `new_session_agent_snapshots` is what keeps
            // every other uninstalled or disabled row out.
            let agents = backend
                .management()
                .list_agents(AgentListRequest {
                    include_disabled: true,
                })
                .await?
                .agents;
            let agents = new_session_agent_snapshots(agents);
            let profiles = backend.management().list_profiles().await?;
            Ok::<_, vibex_backend::BackendError>((agents, profiles))
        });
        self.agent_catalog_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    if this.agent_catalog_generation != generation {
                        return;
                    }
                    let mut should_notify = false;
                    match outcome {
                        Ok(Ok((agents, profiles))) => {
                            let preferred_new_session_agent = this
                                .new_session_agent_id
                                .clone()
                                .or_else(|| {
                                    this.runtime_selection
                                        .as_ref()
                                        .map(|state| state.desired.agent_id.clone())
                                })
                                .or_else(|| {
                                    this.ui_state
                                        .composer
                                        .fallback_default_runtime_selection()
                                        .map(|selection| selection.agent_id.clone())
                                });
                            let next_new_session_agent_id = default_new_session_agent_id(
                                &agents,
                                preferred_new_session_agent.as_ref(),
                            );
                            if this.new_session_agent_id != next_new_session_agent_id {
                                this.new_session_agent_id = next_new_session_agent_id;
                                should_notify = true;
                            }
                            this.sync_home_arena_agent(cx);
                            // Keep the last complete catalog visible while a
                            // profile-only refresh fetches the authoritative
                            // runtime snapshot. Replacing it with an empty
                            // evidence map would hide modes, effort and
                            // feature controls for the duration of the load.
                            if this.runtime_catalog.is_none() {
                                this.runtime_catalog =
                                    Some(Arc::new(build_runtime_option_catalog_for_agents(
                                        &agents,
                                        &profiles,
                                        &BTreeMap::new(),
                                        &BTreeMap::new(),
                                    )));
                                this.runtime_catalog_is_provisional = true;
                                should_notify = true;
                            }
                            if this.runtime_provider_profiles != profiles {
                                this.runtime_provider_profiles = profiles;
                                should_notify = true;
                            }
                            if this.agent_snapshots != agents {
                                this.agent_snapshots = agents;
                                should_notify = true;
                            }
                            this.refresh_agent_auth_contexts(cx);
                            if this.reconcile_new_session_runtime_selection() {
                                should_notify = true;
                                if this.new_session_open {
                                    this.refresh_active_suggestions(ComposerTarget::NewSession, cx);
                                }
                            }
                            this.watch_new_session_agent_downloads(cx);
                            this.load_agent_runtime_catalog(cx);
                        }
                        Ok(Err(error)) => {
                            if error.code == "remote_rpc_concurrency_limit" {
                                tracing::warn!(
                                    target: "vibex_desktop",
                                    error_code = %error.code,
                                    error_message = %error.message,
                                    "Configured runtime catalog deferred due to transient remote RPC concurrency limit"
                                );
                            } else {
                                let next_error = Some(format!(
                                    "Configured runtime catalog unavailable ({}: {})",
                                    error.code, error.message
                                ));
                                if this.runtime_note_error != next_error {
                                    this.runtime_note_error = next_error;
                                    should_notify = true;
                                }
                            }
                            // This read is only the provisional half. A failure
                            // here must not leave the selectors on a catalogue
                            // without probe evidence: the runtime catalogue is a
                            // separate read and that is the one carrying it.
                            this.load_agent_runtime_catalog(cx);
                        }
                        Err(error) => {
                            let next_error =
                                Some(format!("configured runtime catalog task failed: {error}"));
                            if this.runtime_note_error != next_error {
                                this.runtime_note_error = next_error;
                                should_notify = true;
                            }
                            this.load_agent_runtime_catalog(cx);
                        }
                    }
                    if should_notify {
                        cx.notify();
                    }
                });
            },
        ));
    }

    /// Re-reads the overview because the authority said something changed.
    ///
    /// Unlike [`Self::load_agent_overview`], this never aborts a pass in
    /// flight: the client cannot cancel the server's half of it, so an aborted
    /// pass still costs the runtime its reads while the sidebar waits for a
    /// pass that never finishes. Requests that arrive meanwhile fold into one
    /// follow-up, and passes against a paired runtime start no closer together
    /// than its route allows.
    pub(in crate::app) fn request_agent_overview_refresh(
        &mut self,
        trigger: AgentOverviewTrigger,
        cx: &mut Context<Self>,
    ) {
        if self.backend.is_none() {
            return;
        }
        if trigger.needs_agent_catalog() {
            self.remote_reads.overview_needs_catalog = true;
        }
        let now = cx.background_executor().now();
        let min_interval = self.remote_reads.overview_min_interval();
        match self.remote_reads.overview.request(now, min_interval) {
            OverviewRequest::StartNow => self.start_coalesced_agent_overview(cx),
            OverviewRequest::Wait(wait) => self.schedule_agent_overview_followup(wait, cx),
            OverviewRequest::Queued => {}
        }
    }

    /// Commits a catalogue sync whose rows and flagged projections this shell
    /// installed; see `SessionCatalogSync::commit_token`.
    pub(in crate::app) fn commit_session_catalog(&self, token: u64) {
        if let Some(workflow) = self.shared_workflow.as_ref() {
            workflow.agent.commit_session_catalog(token);
        } else if let Some(backend) = self.backend.as_ref() {
            backend.agent().commit_session_catalog(token);
        }
    }

    /// Starts the pass a coalesced request asked for, skipping the Agent and
    /// Profile catalogue unless a reconnect asked for it or none is loaded.
    pub(in crate::app) fn start_coalesced_agent_overview(&mut self, cx: &mut Context<Self>) {
        let needs_catalog = std::mem::take(&mut self.remote_reads.overview_needs_catalog);
        self.remote_reads.overview_light_next = !needs_catalog;
        self.remote_reads.overview_delta_next = true;
        self.load_agent_overview(cx);
        self.remote_reads.overview_light_next = false;
        self.remote_reads.overview_delta_next = false;
    }

    /// Marks the overview pass settled and schedules the follow-up a request
    /// queued behind it.
    pub(in crate::app) fn finish_coalesced_agent_overview(&mut self, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let min_interval = self.remote_reads.overview_min_interval();
        if let Some(wait) = self.remote_reads.overview.finished(now, min_interval) {
            self.schedule_agent_overview_followup(wait, cx);
        }
    }

    pub(in crate::app) fn schedule_agent_overview_followup(
        &mut self,
        wait: Duration,
        cx: &mut Context<Self>,
    ) {
        if self.remote_reads.overview_followup_task.is_some() {
            return;
        }
        self.remote_reads.overview_followup_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                if !wait.is_zero() {
                    cx.background_executor().timer(wait).await;
                }
                let _ = entity.update(cx, |this, cx| {
                    this.remote_reads.overview_followup_task = None;
                    if this.remote_reads.overview.take_followup() {
                        this.start_coalesced_agent_overview(cx);
                    }
                });
            },
        ));
    }

    pub(in crate::app) fn load_agent_overview(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.agent_overview_generation = self.agent_overview_generation.wrapping_add(1);
        let generation = self.agent_overview_generation;
        // This pass reads everything a queued invalidation asked about, so the
        // follow-up folds into it.
        self.remote_reads
            .overview
            .started(cx.background_executor().now());
        self.remote_reads.overview_followup_task = None;
        // Only the coalesced path may skip the Agent and Profile catalogue: an
        // invalidation says session rows changed, while every direct caller is
        // a mutation or a registry change that may have touched the catalogue.
        let include_agent_catalog = !std::mem::take(&mut self.remote_reads.overview_light_next)
            || !self.remote_reads.overview_catalog_loaded;
        // An invalidation-driven pass may read only what changed in the
        // session catalogue (a runtime with `catalog_delta_v1`), and then only
        // the projections the change touched. A direct pass reads it all.
        let catalog_delta = std::mem::take(&mut self.remote_reads.overview_delta_next);
        let authority = self.ui_state.sidebar.active_authority().to_string();
        let reconciles_optimistic_session_deletions =
            self.optimistic_session_deletion_reconciliation_pending;
        let reconciles_optimistic_project_deletions =
            self.optimistic_project_deletion_reconciliation_pending;
        // A provider mutation makes every in-flight enriched catalog stale. A
        // pass that does not read the catalogue leaves those reads alone.
        if include_agent_catalog {
            // This pass reads the catalogue a queued reconnect asked for, so
            // the follow-up behind it can stay light.
            self.remote_reads.overview_needs_catalog = false;
            self.agent_catalog_generation = self.agent_catalog_generation.wrapping_add(1);
        }
        let catalog_generation = self.agent_catalog_generation;
        let overview_runtime_id = self.active_sidebar_runtime_id();
        let sidebar_mutation_epoch = self.sidebar_store.mutation_epoch(&overview_runtime_id);
        let shared_agent = self
            .shared_workflow
            .as_ref()
            .map(|workflow| workflow.agent.clone());
        let local_authority = self.local_authority();
        let reconciles_remote_pending_submissions = local_authority.is_some();
        let known_remote_pending_keys: Vec<(String, VibexSessionId)> =
            if reconciles_remote_pending_submissions {
                self.remote_pending_submission_keys
                    .iter()
                    .map(|(key, session_id)| (key.clone(), session_id.clone()))
                    .collect()
            } else {
                Vec::new()
            };
        // The workspace list the shell already holds stands in for a re-read
        // when the catalogue says no workspace changed. An optimistic project
        // deletion filters that list, so it is never reused while one is open.
        let held_workspaces = (catalog_delta
            && !reconciles_optimistic_project_deletions
            && self.optimistically_removed_project_ids.is_empty()
            && !self.workspaces.is_empty())
        .then(|| self.workspaces.clone());
        let bot_home_workspace_ids = self.bot_shell.bot_home_workspace_ids.clone();
        self.agent_error = None;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let pending_submissions = local_authority
                .as_ref()
                .and_then(|runtime| {
                    runtime
                        .agent()
                        .message_submission()
                        .list_pending_submissions()
                        .ok()
                })
                .unwrap_or_default();

            let (
                catalog,
                workspaces,
                workspace_branches,
                agent_catalog,
                remote_sidebar_organization,
                catalog_commit,
            ) = if !catalog_delta {
                // Cold switch / full overview: run all 5 independent reads
                // concurrently so a remote switch pays 1 RTT instead of 5
                // serial round-trips.
                let catalog_fut = async {
                    if let Some(shared_agent) = shared_agent.as_ref() {
                        shared_agent.sync_session_catalog(true).await
                    } else {
                        backend.agent().sync_session_catalog(true).await
                    }
                };
                let workspaces_fut = async {
                    backend.workspace().list_workspaces().await.map(|list| {
                        let mut workspaces = Vec::with_capacity(list.len());
                        let mut branches = BTreeMap::new();
                        for summary in list {
                            if let Some(branch) = summary
                                .git_branch
                                .filter(|branch| !branch.trim().is_empty())
                            {
                                branches.insert(summary.workspace.id.as_str().to_string(), branch);
                            }
                            workspaces.push((summary.project, summary.workspace));
                        }
                        (workspaces, branches)
                    })
                };
                let agents_fut = async {
                    if include_agent_catalog {
                        Some(
                            backend
                                .management()
                                .list_agents(AgentListRequest {
                                    include_disabled: true,
                                })
                                .await
                                .map(|response| new_session_agent_snapshots(response.agents))
                                .unwrap_or_default(),
                        )
                    } else {
                        None
                    }
                };
                let profiles_fut = async {
                    if include_agent_catalog {
                        Some(backend.management().list_profiles().await)
                    } else {
                        None
                    }
                };
                let sidebar_fut = async {
                    if local_authority.is_none() {
                        Some(backend.sidebar().sidebar_organization().await.ok())
                    } else {
                        None
                    }
                };
                let (cat_res, ws_res, agents_opt, profiles_opt, sidebar_opt) = tokio::join!(
                    catalog_fut,
                    workspaces_fut,
                    agents_fut,
                    profiles_fut,
                    sidebar_fut
                );
                let catalog = cat_res?;
                let (workspaces, workspace_branches) = ws_res?;
                let agent_catalog = match (agents_opt, profiles_opt) {
                    (Some(agents), Some(profiles_res)) => Some((agents, profiles_res?)),
                    _ => None,
                };
                let mut catalog_commit = catalog.commit_token;
                let remote_sidebar_organization = match sidebar_opt {
                    Some(Some(org)) => Some(org),
                    Some(None) => {
                        catalog_commit = None;
                        None
                    }
                    None => None,
                };
                (
                    catalog,
                    workspaces,
                    workspace_branches,
                    agent_catalog,
                    remote_sidebar_organization,
                    catalog_commit,
                )
            } else {
                let catalog = if let Some(shared_agent) = shared_agent.as_ref() {
                    shared_agent.sync_session_catalog(false).await?
                } else {
                    backend.agent().sync_session_catalog(false).await?
                };
                let mut catalog_commit = catalog.commit_token;
                let held_workspaces = held_workspaces.filter(|held| {
                    !catalog.workspaces_changed
                        && catalog.sessions.iter().all(|session| {
                            remote_read_pacing::session_uses_bot_home_workspace(
                                session,
                                &bot_home_workspace_ids,
                            ) || held
                                .iter()
                                .any(|(_, workspace)| workspace.id == session.workspace_id)
                        })
                });
                let need_sidebar = local_authority.is_none() && catalog.sidebar_changed;
                let ws_fut = async {
                    match held_workspaces {
                        Some(held) => Ok((held, BTreeMap::new())),
                        None => backend.workspace().list_workspaces().await.map(|list| {
                            let mut workspaces = Vec::with_capacity(list.len());
                            let mut branches = BTreeMap::new();
                            for summary in list {
                                if let Some(branch) = summary
                                    .git_branch
                                    .filter(|branch| !branch.trim().is_empty())
                                {
                                    branches
                                        .insert(summary.workspace.id.as_str().to_string(), branch);
                                }
                                workspaces.push((summary.project, summary.workspace));
                            }
                            (workspaces, branches)
                        }),
                    }
                };
                let agents_fut = async {
                    if include_agent_catalog {
                        Some(
                            backend
                                .management()
                                .list_agents(AgentListRequest {
                                    include_disabled: true,
                                })
                                .await
                                .map(|response| new_session_agent_snapshots(response.agents))
                                .unwrap_or_default(),
                        )
                    } else {
                        None
                    }
                };
                let profiles_fut = async {
                    if include_agent_catalog {
                        Some(backend.management().list_profiles().await)
                    } else {
                        None
                    }
                };
                let sidebar_fut = async {
                    if need_sidebar {
                        Some(backend.sidebar().sidebar_organization().await.ok())
                    } else {
                        None
                    }
                };
                let (ws_res, agents_opt, profiles_opt, sidebar_opt) =
                    tokio::join!(ws_fut, agents_fut, profiles_fut, sidebar_fut);
                let (workspaces, workspace_branches) = ws_res?;
                let agent_catalog = match (agents_opt, profiles_opt) {
                    (Some(agents), Some(profiles_res)) => Some((agents, profiles_res?)),
                    _ => None,
                };
                let remote_sidebar_organization = match sidebar_opt {
                    Some(Some(org)) => Some(org),
                    Some(None) => {
                        catalog_commit = None;
                        None
                    }
                    None => None,
                };
                (
                    catalog,
                    workspaces,
                    workspace_branches,
                    agent_catalog,
                    remote_sidebar_organization,
                    catalog_commit,
                )
            };
            let sessions = catalog.sessions;
            Ok::<_, vibex_backend::BackendError>((
                sessions,
                pending_submissions,
                workspaces,
                workspace_branches,
                agent_catalog,
                remote_sidebar_organization,
                catalog_commit,
            ))
        });
        self.agent_overview_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    if this.agent_overview_generation != generation {
                        return;
                    }
                    // The pass settled whatever it answered, so a queued
                    // follow-up may start once its interval allows.
                    this.finish_coalesced_agent_overview(cx);
                    if this.ui_state.sidebar.active_authority() != authority {
                        return;
                    }
                    match outcome {
                        Ok(Ok((
                            sessions,
                            pending_submissions,
                            workspaces,
                            workspace_branches,
                            agent_catalog,
                            remote_sidebar_organization,
                            catalog_commit,
                        ))) => {
                            if reconciles_optimistic_session_deletions {
                                // The runtime's answer decides the optimistic
                                // removals: a failed deletion restores its rows
                                // (the ids stopped being hidden when it
                                // settled), and a committed one keeps its rows
                                // hidden through `deleted_session_ids`, which
                                // this load must not undo.
                                this.optimistic_session_deletion_reconciliation_pending = false;
                                this.optimistically_removed_session_ids.clear();
                            }
                            if reconciles_remote_pending_submissions {
                                let active_keys: BTreeSet<&str> = pending_submissions
                                    .iter()
                                    .map(|pending| pending.message_idempotency_key.as_str())
                                    .collect();
                                for (key, session_id) in known_remote_pending_keys {
                                    if !active_keys.contains(key.as_str()) {
                                        this.settle_remote_pending_message_submission(
                                            &session_id,
                                            &key,
                                            MessageSubmissionStatus::Completed,
                                        );
                                    }
                                }
                            }
                            for pending in pending_submissions {
                                this.apply_remote_pending_message_submission(pending);
                            }
                            // A hidden session wins over the list: this read
                            // may have been issued before the deletion it is
                            // racing landed, and rebuilding the row from it is
                            // how a just-deleted session reappears.
                            let mut sessions = this.filter_hidden_sessions(sessions);
                            // This list is read on every sidebar invalidation,
                            // not only at startup, and it carries whole rows.
                            // A new session's still-default `<agent> session`
                            // title would otherwise replace the prompt-derived
                            // name the reader is already looking at, and the
                            // row would flip between the two with every
                            // snapshot in between. Every row goes through the
                            // same reconciliation a live snapshot gets.
                            let mut sessions = std::mem::take(&mut sessions)
                                .into_iter()
                                .map(|session| this.reconcile_pending_new_session_title(session))
                                .collect::<Vec<_>>();
                            // A project deleted optimistically (and its
                            // sessions) stays hidden while the authoritative
                            // deletion is still in flight. Once the deletion
                            // settles, the reconciliation flag lets the
                            // backend's authoritative rows win again — either
                            // confirming the deletion or restoring the rows
                            // after a failure.
                            if reconciles_optimistic_project_deletions {
                                this.optimistic_project_deletion_reconciliation_pending = false;
                                this.optimistically_removed_project_ids.clear();
                            } else if !this.optimistically_removed_project_ids.is_empty() {
                                sessions.retain(|session| {
                                    !this
                                        .optimistically_removed_project_ids
                                        .contains(session.project_id.as_str())
                                });
                            }
                            let pending_session =
                                this.pending_new_session.as_ref().and_then(|pending| {
                                    this.sessions
                                        .iter()
                                        .find(|session| session.id == pending.session_id)
                                        .cloned()
                                });
                            if let Some(pending_session) = pending_session
                                && !sessions
                                    .iter()
                                    .any(|session| session.id == pending_session.id)
                            {
                                sessions.insert(0, pending_session);
                            }
                            let mut scoped_focus_record_history = false;
                            let mut scoped_focus_locate = false;
                            if let Some((target_rt, reveal_sid)) =
                                this.pending_clone_reveal_session.as_ref()
                                && this.runtime_registry.active_runtime_id() == target_rt.as_str()
                            {
                                let target_rt = target_rt.clone();
                                let reveal_sid = reveal_sid.clone();
                                this.pending_clone_reveal_session = None;
                                if let Some(session) = sessions.iter().find(|s| s.id == reveal_sid)
                                {
                                    if this.bot_shell.bot_mode
                                        && !this.is_bot_session_record(session)
                                    {
                                        this.bot_shell.bot_mode = false;
                                        this.bot_shell.nsh_subview = None;
                                        this.bot_shell.nsh_file_preview = None;
                                        this.bot_shell.nsh_idle_review_open = false;
                                        this.pause_bot_nsh_host();
                                    }
                                    this.selected_session_id = Some(reveal_sid);
                                    this.new_session_open = false;
                                    this.reveal_runtime_in_sidebar(&target_rt, true);
                                    scoped_focus_locate = true;
                                }
                            }
                            if let Some((target_rt, focus_sid)) =
                                this.pending_scoped_session_focus.as_ref()
                                && this.runtime_registry.active_runtime_id() == target_rt.as_str()
                            {
                                let target_rt = target_rt.clone();
                                let focus_sid = focus_sid.clone();
                                this.pending_scoped_session_focus = None;
                                let record_history =
                                    std::mem::take(&mut this.pending_scoped_session_record_history);
                                let locate_in_sidebar =
                                    std::mem::take(&mut this.pending_scoped_session_locate);
                                if let Some(session) = sessions.iter().find(|s| s.id == focus_sid) {
                                    if this.bot_shell.bot_mode
                                        && !this.is_bot_session_record(session)
                                    {
                                        this.bot_shell.bot_mode = false;
                                        this.bot_shell.nsh_subview = None;
                                        this.bot_shell.nsh_file_preview = None;
                                        this.bot_shell.nsh_idle_review_open = false;
                                        this.pause_bot_nsh_host();
                                    }
                                    this.selected_session_id = Some(focus_sid);
                                    this.new_session_open = false;
                                    this.ui_state.workbench.active_tab = "agent".to_string();
                                    this.reveal_runtime_in_sidebar(&target_rt, locate_in_sidebar);
                                    scoped_focus_record_history = record_history;
                                    scoped_focus_locate = locate_in_sidebar;
                                    this.queue_ui_state();
                                }
                            }
                            let mut scoped_new_session_target: Option<Option<ProjectId>> = None;
                            let mut scoped_new_session_folder: Option<String> = None;
                            let mut scoped_new_session_group: Option<String> = None;
                            let mut scoped_open_project_menu = false;
                            if let Some(target_rt) =
                                this.pending_scoped_new_session_runtime.as_ref()
                                && this.runtime_registry.active_runtime_id() == target_rt.as_str()
                            {
                                this.pending_scoped_new_session_runtime = None;
                                scoped_new_session_target =
                                    Some(this.pending_scoped_new_session_project.take());
                                scoped_new_session_folder =
                                    this.pending_scoped_new_session_folder.take();
                                scoped_new_session_group =
                                    this.pending_scoped_new_session_group.take();
                                scoped_open_project_menu =
                                    std::mem::take(&mut this.pending_scoped_new_project_menu);
                                this.new_session_open = true;
                                this.reset_new_session_right_panels(cx);
                                this.new_session_folder_id = None;
                                this.new_session_group_id = None;
                                this.ui_state.workbench.active_tab = "agent".to_string();
                                this.queue_ui_state();
                            }
                            let mut preferred = this
                                .selected_session_id
                                .as_ref()
                                .filter(|selected| {
                                    sessions.iter().any(|session| &session.id == *selected)
                                        || (!this.session_hidden_from_sidebar(selected.as_str())
                                            && (this
                                                .delegated_sessions
                                                .contains_key(selected.as_str())
                                                || this
                                                    .ui_state
                                                    .sidebar
                                                    .organization
                                                    .group_of_session(selected.as_str())
                                                    .is_some()))
                                })
                                .cloned()
                                .or_else(|| sessions.first().map(|session| session.id.clone()));
                            // A pass that skipped the catalogue keeps the
                            // Agents and Profiles the last full pass installed.
                            if let Some((agents, profiles)) = agent_catalog {
                                this.remote_reads.overview_catalog_loaded = true;
                                let preferred_new_session_agent = this
                                    .new_session_agent_id
                                    .clone()
                                    .or_else(|| {
                                        this.runtime_selection
                                            .as_ref()
                                            .map(|state| state.desired.agent_id.clone())
                                    })
                                    .or_else(|| {
                                        this.ui_state
                                            .composer
                                            .fallback_default_runtime_selection()
                                            .map(|selection| selection.agent_id.clone())
                                    });
                                this.new_session_agent_id = default_new_session_agent_id(
                                    &agents,
                                    preferred_new_session_agent.as_ref(),
                                );
                                this.sync_home_arena_agent(cx);
                                if this.agent_catalog_generation == catalog_generation
                                    && this.runtime_catalog.is_none()
                                {
                                    this.runtime_catalog =
                                        Some(Arc::new(build_runtime_option_catalog_for_agents(
                                            &agents,
                                            &profiles,
                                            &BTreeMap::new(),
                                            &BTreeMap::new(),
                                        )));
                                    this.runtime_catalog_is_provisional = true;
                                }
                                this.runtime_provider_profiles = profiles;
                                this.agent_snapshots = agents;
                                this.refresh_agent_auth_contexts(cx);
                                this.watch_new_session_agent_downloads(cx);
                            }
                            // Same rule the per-snapshot merge keeps: an
                            // authoritative list is one read, and a terminal
                            // session read without its link is not the
                            // authority withdrawing the PTY. Side-chat sessions
                            // stay out of the main sidebar list and live in
                            // `side_chat_sessions_by_id`.
                            let mut root_sessions = Vec::with_capacity(sessions.len());
                            for session in sessions {
                                let session = this.retain_known_terminal_link(session);
                                if this.is_side_chat_session_id(session.id.as_str()) {
                                    this.side_chat_sessions_by_id
                                        .insert(session.id.as_str().to_string(), session);
                                } else {
                                    root_sessions.push(session);
                                }
                            }
                            this.sessions = root_sessions;
                            // The read is authoritative for whole rows, so a
                            // dispatch whose turn it shows settled is answered
                            // here rather than by the submission that armed it.
                            this.reconcile_pending_agent_turns();
                            this.refresh_active_side_chat_snapshots(cx);
                            // The list replaces every row at once, so it never
                            // passes through the per-snapshot wake below. A
                            // settle that reached this shell only through this
                            // read — the remote client's invalidation, or a
                            // lagged fanout that swallowed the snapshot — has to
                            // wake a waiting auto-send here.
                            this.wake_composer_queue_after_overview();
                            // The delegated children are read after the root
                            // list, from the runtime's ownership edges, so a
                            // child that is not a navigation row still has a
                            // registry entry and a tree node. Against a paired
                            // runtime the walk is paced, because this list is
                            // re-read on every sidebar invalidation.
                            this.request_delegated_refresh(cx);
                            // Root metadata is now available. Owned sessions
                            // remain lazy and must not lose restored queues just
                            // because the overview does not enumerate them.
                            this.sessions_loaded = true;
                            // The inactivity window runs against a complete
                            // list, and only once per requested pass: a failed
                            // archive reloads this overview, and retrying there
                            // would loop on the session that just failed.
                            if std::mem::take(&mut this.auto_archive_pass_pending) {
                                this.apply_auto_archive_sessions(unix_timestamp_ms(), cx);
                            }
                            this.apply_pending_scheduled_titles();
                            if this.ui_state.workbench.active_tab == "management" {
                                this.sync_management_agent_ordering(cx);
                            }
                            // Rehydrate both project defaults and explicit
                            // session overrides for every authoritative row.
                            // `restored_auto_continue_session_ids` only knows
                            // about persisted per-session `true` values, so a
                            // project-enabled session must be added here too.
                            this.rehydrate_auto_continue_session_ids();
                            let workspaces = if reconciles_optimistic_project_deletions
                                || this.optimistically_removed_project_ids.is_empty()
                            {
                                workspaces
                            } else {
                                workspaces
                                    .into_iter()
                                    .filter(|(project, _)| {
                                        !this
                                            .optimistically_removed_project_ids
                                            .contains(project.id.as_str())
                                    })
                                    .collect()
                            };
                            let workspaces_changed = this.workspaces != workspaces;
                            this.workspaces = workspaces;
                            if workspaces_changed {
                                this.notify_forge_hub_workspaces_changed(cx);
                            }
                            this.seed_workspace_contexts_from_overview_branches(
                                &workspace_branches,
                            );
                            let active_workspace_ids = this
                                .workspaces
                                .iter()
                                .map(|(_, workspace)| workspace.id.as_str().to_string())
                                .collect::<BTreeSet<_>>();
                            this.code_workbench.update(cx, |workbench, cx| {
                                workbench.detach_workspace_if(
                                    |id| !active_workspace_ids.contains(id),
                                    cx,
                                );
                            });
                            let auto_continue_sessions = this
                                .sessions
                                .iter()
                                .chain(this.delegated_sessions.values())
                                .filter(|session| {
                                    this.auto_continue_session_ids.contains(session.id.as_str())
                                })
                                .map(|session| session.id.clone())
                                .collect::<Vec<_>>();
                            for session_id in auto_continue_sessions {
                                this.sync_auto_continue_for_session(&session_id, cx);
                            }
                            if this.remote_client.is_none()
                                && this.ui_state.composer.queue_send_mode
                                    == ComposerQueueSendMode::Manual
                            {
                                this.composer_queue_manual_session_ids.extend(
                                    this.sessions
                                        .iter()
                                        .chain(this.delegated_sessions.values())
                                        .map(|session| session.id.as_str().to_string()),
                                );
                            }
                            let mut sidebar_installed = remote_sidebar_organization.is_none();
                            if let Some(snapshot) = remote_sidebar_organization.as_ref()
                                && this.has_remote_authority()
                                && this.sidebar_store.mutation_epoch(&overview_runtime_id)
                                    == sidebar_mutation_epoch
                                && !this
                                    .sidebar_store
                                    .has_in_flight_mutations(&overview_runtime_id)
                            {
                                this.apply_remote_sidebar_organization_snapshot(snapshot);
                                this.sync_remote_composer_queue_edit_holds(cx);
                                this.refresh_active_side_chat_snapshots(cx);
                                this.acknowledge_remote_actively_viewed_unread(snapshot, cx);
                                this.sync_unsynced_remote_composer_queue_messages(cx);
                                this.sidebar_store
                                    .take_deferred_snapshot_refresh(&overview_runtime_id);
                                sidebar_installed = true;
                            } else if !sidebar_installed
                                && remote_sidebar_organization.is_some()
                                && this.has_remote_authority()
                            {
                                if this
                                    .sidebar_store
                                    .has_in_flight_mutations(&overview_runtime_id)
                                {
                                    this.sidebar_store
                                        .mark_deferred_snapshot_refresh(&overview_runtime_id);
                                } else {
                                    this.refresh_runtime_sidebar_organization_snapshot(
                                        overview_runtime_id.clone(),
                                        authority.clone(),
                                        cx,
                                    );
                                }
                            }
                            // Rows, workspaces and (when flagged) the sidebar
                            // organisation are installed: the revision they
                            // were read at is now this shell's.
                            if let Some(token) = catalog_commit.filter(|_| sidebar_installed) {
                                this.commit_session_catalog(token);
                            }
                            let sessions_empty = this.sessions.is_empty();
                            if preferred
                                .as_ref()
                                .is_some_and(|sid| this.is_side_chat_session_id(sid.as_str()))
                            {
                                preferred = this.sessions.first().map(|session| session.id.clone());
                            }
                            if !this.bot_shell.bot_mode
                                && preferred
                                    .as_ref()
                                    .is_some_and(|sid| this.is_bot_session(sid))
                            {
                                preferred = this
                                    .sessions
                                    .iter()
                                    .find(|session| {
                                        !this.is_bot_session(&session.id)
                                            && !this.is_bot_home_workspace_id(&session.workspace_id)
                                    })
                                    .map(|session| session.id.clone());
                            }
                            this.reconcile_sidebar_state();
                            let valid_cached_project =
                                this.new_session_workspace.project_id.clone().filter(
                                    |project_id| {
                                        this.workspaces.iter().any(|(project, workspace)| {
                                            project.id == *project_id
                                                && !this.is_bot_home_workspace_record(workspace)
                                        })
                                    },
                                );
                            if let Some(explicit_project_id) = scoped_new_session_target {
                                this.new_session_workspace_needs_inferred_target = false;
                                let folder_target =
                                    scoped_new_session_folder.as_deref().and_then(|folder_id| {
                                        this.new_session_target_for_folder(folder_id)
                                    });
                                let group_target = scoped_new_session_group
                                    .as_deref()
                                    .and_then(|group_id| {
                                        this.ui_state.sidebar.organization.group(group_id).cloned()
                                    })
                                    .and_then(|group| {
                                        vibex_core::WorkspaceId::parse(&group.workspace_id)
                                            .ok()
                                            .filter(|workspace_id| {
                                                this.workspaces.iter().any(|(_, workspace)| {
                                                    workspace.id == *workspace_id
                                                })
                                            })
                                            .map(NewSessionOpenTarget::Workspace)
                                            .or_else(|| {
                                                ProjectId::parse(&group.project_id)
                                                    .ok()
                                                    .map(NewSessionOpenTarget::Project)
                                            })
                                    });
                                let target = folder_target
                                    .or(group_target)
                                    .or_else(|| {
                                        explicit_project_id.map(NewSessionOpenTarget::Project)
                                    })
                                    .or_else(|| {
                                        valid_cached_project.map(NewSessionOpenTarget::Project)
                                    })
                                    .or_else(|| this.inferred_new_session_target());
                                if let Some(target) = target {
                                    if let NewSessionOpenTarget::Project(project_id) = &target
                                        && let Some((_, origin_workspace)) =
                                            this.current_checkout_for_project(project_id)
                                    {
                                        this.ui_state.workbench.selected_workspace_id =
                                            Some(origin_workspace.id.as_str().to_string());
                                        this.queue_ui_state();
                                    }
                                    this.pending_new_session_workspace_setup = Some(target);
                                    this.pending_new_session_folder_setup =
                                        scoped_new_session_folder;
                                    this.pending_new_session_group_setup = scoped_new_session_group;
                                } else {
                                    this.new_session_workspace.project_id = None;
                                    this.new_session_workspace.origin_workspace_id = None;
                                    this.new_session_workspace.fixed_workspace = None;
                                    this.new_session_workspace.eligibility = None;
                                    this.pending_new_session_folder_setup = None;
                                    this.pending_new_session_group_setup = None;
                                    this.sync_code_workbench_for_new_session(cx);
                                }
                                if scoped_open_project_menu {
                                    this.pending_new_session_open_project_menu = true;
                                }
                            } else if std::mem::take(
                                &mut this.new_session_workspace_needs_inferred_target,
                            ) && this.new_session_open
                            {
                                let target = valid_cached_project
                                    .map(NewSessionOpenTarget::Project)
                                    .or_else(|| this.inferred_new_session_target());
                                if let Some(target) = target {
                                    this.pending_new_session_workspace_setup = Some(target);
                                } else {
                                    this.new_session_workspace.project_id = None;
                                    this.new_session_workspace.origin_workspace_id = None;
                                    this.new_session_workspace.fixed_workspace = None;
                                    this.new_session_workspace.eligibility = None;
                                    this.sync_code_workbench_for_new_session(cx);
                                }
                            } else if this.new_session_open
                                && this.new_session_workspace.project_id.is_some()
                                && valid_cached_project.is_none()
                            {
                                if let Some(target) = this.inferred_new_session_target() {
                                    this.pending_new_session_workspace_setup = Some(target);
                                } else {
                                    this.new_session_workspace.project_id = None;
                                    this.new_session_workspace.origin_workspace_id = None;
                                    this.new_session_workspace.fixed_workspace = None;
                                    this.new_session_workspace.eligibility = None;
                                    this.sync_code_workbench_for_new_session(cx);
                                }
                            }
                            let focal_snapshot = this.snapshot_focal_sidebar_mirror();
                            let preserve_org = this
                                .sidebar_store
                                .has_in_flight_mutations(&focal_snapshot.runtime_id);
                            this.sidebar_mirrors
                                .upsert_with_barrier(focal_snapshot, preserve_org);
                            this.schedule_composer_queue_flush(cx);
                            this.recover_session_group_presentations(cx);
                            this.publish_sidebar_invalidation();
                            if this.reconcile_new_session_runtime_selection()
                                && this.new_session_open
                            {
                                this.refresh_active_suggestions(ComposerTarget::NewSession, cx);
                            }
                            if !this.initial_new_session_panel_handled {
                                this.initial_new_session_panel_handled = true;
                                let was_new_session = this.new_session_open;
                                if !(this.ui_state.bot_sidebar.enabled && this.bot_shell.bot_mode) {
                                    this.new_session_open = resolve_initial_new_session_open(
                                        this.new_session_open,
                                        sessions_empty,
                                        this.ui_state.desktop_behavior.startup_destination,
                                    );
                                }
                                if !this.new_session_open {
                                    this.home_arena.update(cx, |arena, cx| arena.close(cx));
                                } else if !was_new_session {
                                    this.reset_new_session_right_panels(cx);
                                }
                                this.initial_new_session_setup_pending =
                                    this.new_session_open && !this.new_session_draft_initialized;
                            }
                            this.sync_agent_streaming_surface_visibility();
                            if this.new_session_open {
                                // The overview may finish after the user has opened the
                                // New Session home. Reconcile its data, but never let the
                                // background refresh navigate away from that explicit view.
                                if preferred.is_none() {
                                    this.selected_session_id = None;
                                    this.timeline = TimelineModel::default();
                                    this.timeline_row_sizes = Rc::new(Vec::new());
                                    this.invalidate_timeline_render_caches();
                                    this.runtime_selection = None;
                                    this.token_usage = None;
                                }
                                if this.pending_new_session_workspace_setup.is_none()
                                    && !this.initial_new_session_setup_pending
                                {
                                    this.sync_code_workbench_for_new_session(cx);
                                }
                                this.agent_loading = false;
                                this.finish_startup_loading(cx);
                            } else if this.ui_state.bot_sidebar.enabled && this.bot_shell.bot_mode {
                                // When the workbench is already showing Bots (for example on launch
                                // with Bots placed first), keep the Bot stage active and avoid
                                // marking a Projects session read from the background overview pass.
                                if this.bot_shell.last_non_bot_session_id.is_none()
                                    && let Some(session_id) = preferred.as_ref()
                                    && !this.is_bot_session(session_id)
                                {
                                    this.bot_shell.last_non_bot_session_id =
                                        Some(session_id.clone());
                                }
                                if this.timeline_load_updates.upgrade().is_none() {
                                    this.agent_loading = false;
                                }
                                this.finish_startup_loading(cx);
                            } else if let Some(session_id) = preferred {
                                this.select_session_with_history(session_id, false, cx);
                                if scoped_focus_record_history {
                                    this.push_current_navigation_entry();
                                }
                                if scoped_focus_locate {
                                    this.pending_sidebar_locate_selected = true;
                                }
                            } else {
                                this.selected_session_id = None;
                                this.timeline = TimelineModel::default();
                                this.timeline_row_sizes = Rc::new(Vec::new());
                                this.invalidate_timeline_render_caches();
                                this.runtime_selection = None;
                                this.token_usage = None;
                                this.agent_loading = false;
                                this.finish_startup_loading(cx);
                            }
                            this.refresh_workspace_contexts_after_overview(cx);
                            // A newer configured catalogue owns the enrichment
                            // when it started after this overview: it installs
                            // the newer Agent and Profile snapshot this read
                            // would otherwise overwrite, and it loads the
                            // runtime catalogue on both success and failure.
                            // Loading here too would cancel those newer
                            // snapshots on the way to the same catalogue. A
                            // pass that skipped the catalogue invalidated
                            // nothing, so the catalogue it would reload is the
                            // one already installed.
                            if this.agent_catalog_generation == catalog_generation
                                && include_agent_catalog
                            {
                                this.load_agent_runtime_catalog(cx);
                            }
                        }
                        Ok(Err(error)) => {
                            if this.sessions.is_empty() && this.timeline.session_id.is_none() {
                                this.agent_loading = false;
                            }
                            this.agent_error = Some(format!("{}: {}", error.code, error.message));
                            this.finish_startup_loading(cx);
                            // The overview's failed start already invalidated
                            // any catalogue read before it. Load the catalogue
                            // here too so a failed session/workspace read cannot
                            // strand the provisional options this shell already
                            // installed.
                            if include_agent_catalog {
                                this.load_agent_runtime_catalog(cx);
                            }
                        }
                        Err(error) => {
                            if this.sessions.is_empty() && this.timeline.session_id.is_none() {
                                this.agent_loading = false;
                            }
                            this.agent_error = Some(format!("agent overview task failed: {error}"));
                            this.finish_startup_loading(cx);
                            if include_agent_catalog {
                                this.load_agent_runtime_catalog(cx);
                            }
                        }
                    }
                    cx.notify();
                });
            },
        ));
    }

    pub(crate) fn refresh_workspace_contexts(&mut self, cx: &mut Context<Self>) {
        self.start_workspace_context_refresh(None, cx);
    }

    /// Seeds provisional Git availability from workspace summaries already
    /// returned by `list_workspaces` so the right rail's Git entry can light
    /// up on the first overview without waiting for every workspace's full
    /// worktree/status probe to settle.
    pub(in crate::app) fn seed_workspace_contexts_from_overview_branches(
        &mut self,
        branches: &BTreeMap<String, String>,
    ) {
        for (project, workspace) in &self.workspaces {
            let workspace_id = workspace.id.as_str();
            let branch = branches.get(workspace_id);
            let likely_git = branch.is_some() || workspace.mode == WorkspaceMode::VibexWorktree;
            if !likely_git {
                continue;
            }
            match self.workspace_contexts.get_mut(workspace_id) {
                Some(existing) => {
                    if !existing.git_available {
                        existing.git_available = true;
                    }
                    if existing.branch.is_none()
                        && let Some(branch) = branch
                    {
                        existing.branch = Some(branch.clone());
                    }
                }
                None => {
                    self.workspace_contexts.insert(
                        workspace_id.to_string(),
                        WorkspaceContextProjection {
                            project_id: project.id.clone(),
                            project_name: project.name.clone(),
                            workspace_id: workspace.id.clone(),
                            workspace_mode: workspace.mode,
                            workspace_root: workspace.root_path.clone(),
                            branch: branch.cloned(),
                            managed_worktree_id: None,
                            git_available: true,
                            git_dirty: false,
                            worktree_lifecycle_state: None,
                        },
                    );
                }
            }
        }
    }

    /// Applies a single-workspace live `git_status` result observed by
    /// `CodeWorkbench` straight into `workspace_contexts`, so the active
    /// session's Git entry becomes available as soon as its own status probe
    /// finishes rather than waiting behind every other workspace on a remote
    /// runtime.
    pub(in crate::app) fn record_active_workspace_git_status(
        &mut self,
        workspace_id: &vibex_core::WorkspaceId,
        branch: Option<&str>,
        dirty: bool,
        cx: &mut Context<Self>,
    ) {
        let mut changed = false;
        match self.workspace_contexts.get_mut(workspace_id.as_str()) {
            Some(context) => {
                if !context.git_available {
                    context.git_available = true;
                    changed = true;
                }
                if context.git_dirty != dirty {
                    context.git_dirty = dirty;
                    changed = true;
                }
                if let Some(branch) = branch
                    && context.branch.as_deref() != Some(branch)
                {
                    context.branch = Some(branch.to_string());
                    changed = true;
                }
            }
            None => {
                if let Some((project, workspace)) = self
                    .workspaces
                    .iter()
                    .find(|(_, workspace)| &workspace.id == workspace_id)
                {
                    self.workspace_contexts.insert(
                        workspace_id.as_str().to_string(),
                        WorkspaceContextProjection {
                            project_id: project.id.clone(),
                            project_name: project.name.clone(),
                            workspace_id: workspace.id.clone(),
                            workspace_mode: workspace.mode,
                            workspace_root: workspace.root_path.clone(),
                            branch: branch.map(str::to_string),
                            managed_worktree_id: None,
                            git_available: true,
                            git_dirty: dirty,
                            worktree_lifecycle_state: None,
                        },
                    );
                    changed = true;
                }
            }
        }
        let is_active = self.active_right_rail_workspace_id().as_ref() == Some(workspace_id);
        if changed {
            self.reconcile_sidebar_state();
        }
        if changed || is_active {
            self.sync_unified_right_workbench_snapshot(cx);
            cx.notify();
        }
    }

    /// Marks the active workspace as non-Git immediately when `CodeWorkbench`
    /// observes a missing-repository error, avoiding a stale seeded Git entry.
    pub(in crate::app) fn record_active_workspace_git_unavailable(
        &mut self,
        workspace_id: &vibex_core::WorkspaceId,
        cx: &mut Context<Self>,
    ) {
        let mut changed = false;
        match self.workspace_contexts.get_mut(workspace_id.as_str()) {
            Some(context) => {
                if context.git_available || context.branch.is_some() || context.git_dirty {
                    context.git_available = false;
                    context.branch = None;
                    context.git_dirty = false;
                    changed = true;
                }
            }
            None => {
                if let Some((project, workspace)) = self
                    .workspaces
                    .iter()
                    .find(|(_, workspace)| &workspace.id == workspace_id)
                {
                    self.workspace_contexts.insert(
                        workspace_id.as_str().to_string(),
                        WorkspaceContextProjection {
                            project_id: project.id.clone(),
                            project_name: project.name.clone(),
                            workspace_id: workspace.id.clone(),
                            workspace_mode: workspace.mode,
                            workspace_root: workspace.root_path.clone(),
                            branch: None,
                            managed_worktree_id: None,
                            git_available: false,
                            git_dirty: false,
                            worktree_lifecycle_state: None,
                        },
                    );
                    changed = true;
                }
            }
        }
        if changed {
            self.reconcile_sidebar_state();
            self.sync_unified_right_workbench_snapshot(cx);
            cx.notify();
        }
    }

    /// Re-reads workspace contexts because the authority's git state moved.
    ///
    /// A git invalidation does not say which workspace moved and leaves every
    /// session timestamp alone, so against a paired runtime every recorded
    /// read is forgotten and the overview's paced refresh re-reads them, at
    /// most once per interval with one trailing refresh.
    pub(in crate::app) fn invalidate_workspace_contexts(&mut self, cx: &mut Context<Self>) {
        if self.backend.is_none() {
            return;
        }
        self.remote_reads.workspace_contexts.invalidate_all();
        self.refresh_workspace_contexts_after_overview(cx);
    }

    /// Refreshes the workspace contexts an overview made stale.
    ///
    /// Only the workspaces that changed — a new or edited record, a missing
    /// context, or a session active inside since the last read — are read, and
    /// an in-flight refresh coalesces follow-ups instead of stacking overlapping
    /// git probes. Against a paired runtime, passes are additionally spaced by
    /// [`remote_read_pacing::WORKSPACE_CONTEXT_REMOTE_MIN_INTERVAL`], except
    /// when the currently active workspace has no context yet so its Git entry
    /// never waits out a 30-second cooldown. The workspace list itself comes
    /// from the overview that just landed.
    pub(in crate::app) fn refresh_workspace_contexts_after_overview(
        &mut self,
        cx: &mut Context<Self>,
    ) {
        let newest = remote_read_pacing::newest_session_update_by_workspace(
            self.sessions.iter().chain(self.delegated_sessions.values()),
        );
        let stale = self.remote_reads.workspace_contexts.stale_workspace_ids(
            &self.workspaces,
            &newest,
            |id| self.workspace_contexts.contains_key(id),
        );
        if stale.is_empty() {
            return;
        }
        let active_missing_workspace_id = self
            .active_right_rail_workspace_id()
            .map(|id| id.as_str().to_string())
            .filter(|id| stale.contains(id) && !self.workspace_contexts.contains_key(id));
        let wait = if self.remote_reads.route.is_some() {
            self.remote_reads
                .workspace_contexts
                .wait(cx.background_executor().now())
        } else {
            Duration::ZERO
        };
        if self.remote_reads.workspace_contexts.in_flight() {
            self.remote_reads.workspace_contexts.mark_pending();
            self.schedule_trailing_workspace_context_refresh(wait, cx);
            return;
        }
        if !wait.is_zero() {
            if let Some(active_id) = active_missing_workspace_id {
                let has_other_stale = stale.len() > 1;
                let mut only_active = BTreeSet::new();
                only_active.insert(active_id);
                self.start_workspace_context_refresh(Some(only_active), cx);
                if has_other_stale {
                    self.remote_reads.workspace_contexts.mark_pending();
                }
                return;
            }
            self.remote_reads.workspace_contexts.mark_pending();
            self.schedule_trailing_workspace_context_refresh(wait, cx);
            return;
        }
        self.start_workspace_context_refresh(Some(stale), cx);
    }

    pub(in crate::app) fn schedule_trailing_workspace_context_refresh(
        &mut self,
        wait: Duration,
        cx: &mut Context<Self>,
    ) {
        // A refresh in flight re-checks what is pending when it settles.
        if wait.is_zero() || self.remote_reads.workspace_context_trailing_task.is_some() {
            return;
        }
        self.remote_reads.workspace_context_trailing_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                cx.background_executor().timer(wait).await;
                let _ = entity.update(cx, |this, cx| {
                    this.remote_reads.workspace_context_trailing_task = None;
                    if this.remote_reads.workspace_contexts.take_pending() {
                        this.refresh_workspace_contexts_after_overview(cx);
                    }
                });
            },
        ));
    }

    /// Reads workspace contexts: every workspace the authority lists when
    /// `only` is `None`, or just the named ones out of the list the workbench
    /// already holds.
    ///
    /// The currently active workspace is probed first and each workspace's
    /// projection is applied as soon as it resolves instead of blocking the
    /// UI until every workspace on a remote host has settled.
    pub(in crate::app) fn start_workspace_context_refresh(
        &mut self,
        only: Option<BTreeSet<String>>,
        cx: &mut Context<Self>,
    ) {
        enum WorkspaceContextRefreshMessage {
            WorkspacesLoaded {
                workspaces: Vec<(ProjectRecord, WorkspaceRecord)>,
                branches: BTreeMap<String, String>,
            },
            ContextReady {
                workspace_id: String,
                context: WorkspaceContextProjection,
            },
            Finished {
                targets: Vec<(ProjectRecord, WorkspaceRecord)>,
            },
            Failed(vibex_backend::BackendError),
        }

        fn prioritize_active_workspace(
            targets: &mut Vec<(ProjectRecord, WorkspaceRecord)>,
            active_workspace_id: Option<&vibex_core::WorkspaceId>,
        ) {
            if let Some(active_id) = active_workspace_id
                && let Some(position) = targets
                    .iter()
                    .position(|(_, workspace)| workspace.id == *active_id)
                && position > 0
            {
                let active = targets.remove(position);
                targets.insert(0, active);
            }
        }

        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.workspace_context_generation = self.workspace_context_generation.wrapping_add(1);
        let generation = self.workspace_context_generation;
        self.remote_reads
            .workspace_contexts
            .started(cx.background_executor().now());
        self.remote_reads.workspace_context_trailing_task = None;
        let newest = remote_read_pacing::newest_session_update_by_workspace(
            self.sessions.iter().chain(self.delegated_sessions.values()),
        );
        let authority = self.ui_state.sidebar.active_authority().to_string();
        let active_workspace_id = self.active_right_rail_workspace_id();
        let capabilities = backend.capabilities();
        let can_read_worktrees = capabilities.git.supports(BackendOperation::GitWorktreeRead);
        let can_read_status = capabilities.git.supports(BackendOperation::GitStatus);
        let known = only.map(|only| {
            self.workspaces
                .iter()
                .filter(|(_, workspace)| only.contains(workspace.id.as_str()))
                .cloned()
                .collect::<Vec<_>>()
        });
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            use futures_util::StreamExt as _;
            let mut targets = match known {
                Some(known) => known,
                None => match backend.workspace().list_workspaces().await {
                    Ok(summaries) => {
                        let mut targets = Vec::with_capacity(summaries.len());
                        let mut branches = BTreeMap::new();
                        for summary in summaries {
                            if let Some(branch) = summary
                                .git_branch
                                .filter(|branch| !branch.trim().is_empty())
                            {
                                branches.insert(summary.workspace.id.as_str().to_string(), branch);
                            }
                            targets.push((summary.project, summary.workspace));
                        }
                        if tx
                            .send(WorkspaceContextRefreshMessage::WorkspacesLoaded {
                                workspaces: targets.clone(),
                                branches,
                            })
                            .is_err()
                        {
                            return;
                        }
                        targets
                    }
                    Err(error) => {
                        let _ = tx.send(WorkspaceContextRefreshMessage::Failed(error));
                        return;
                    }
                },
            };
            prioritize_active_workspace(&mut targets, active_workspace_id.as_ref());
            let mut stream = futures_util::stream::iter(targets.iter().cloned())
                .map(|(project, workspace)| {
                    let backend = backend.clone();
                    async move {
                        // `git_worktree_snapshot` already carries the full
                        // `GitProjectEligibility` snapshot; only fall back to
                        // `git_worktree_eligibility` when snapshot reading fails.
                        let lifecycle = if can_read_worktrees {
                            backend
                                .git()
                                .git_worktree_snapshot(workspace.id.clone())
                                .await
                                .ok()
                        } else {
                            None
                        };
                        let eligibility = if let Some(snapshot) = lifecycle.as_ref() {
                            Some(snapshot.eligibility.clone())
                        } else if can_read_worktrees {
                            backend
                                .git()
                                .git_worktree_eligibility(workspace.id.clone())
                                .await
                                .ok()
                        } else {
                            None
                        };
                        let skip_status = eligibility.as_ref().is_some_and(|eligibility| {
                            matches!(
                                eligibility.disabled_reason,
                                Some(
                                    vibex_core::GitProjectIneligibleReason::PathMissing
                                        | vibex_core::GitProjectIneligibleReason::PathNotDirectory
                                        | vibex_core::GitProjectIneligibleReason::GitUnavailable
                                        | vibex_core::GitProjectIneligibleReason::NotWorkingTree
                                        | vibex_core::GitProjectIneligibleReason::BareRepository
                                )
                            )
                        });
                        let status = if can_read_status && !skip_status {
                            backend.git().git_status(workspace.id.clone()).await.ok()
                        } else {
                            None
                        };
                        let context = WorkspaceContextProjection::from_authoritative(
                            &project,
                            &workspace,
                            eligibility.as_ref(),
                            lifecycle.as_ref(),
                            status.as_ref().and_then(|status| status.branch.as_deref()),
                            status.as_ref().is_some_and(|status| status.dirty),
                            status.is_some(),
                        );
                        (workspace.id.as_str().to_string(), context)
                    }
                })
                .buffer_unordered(WORKSPACE_CONTEXT_READ_CONCURRENCY);
            while let Some((workspace_id, context)) = stream.next().await {
                if tx
                    .send(WorkspaceContextRefreshMessage::ContextReady {
                        workspace_id,
                        context,
                    })
                    .is_err()
                {
                    return;
                }
            }
            drop(stream);
            let _ = tx.send(WorkspaceContextRefreshMessage::Finished { targets });
        });
        self.workspace_context_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let mut settled = false;
                while let Some(message) = rx.recv().await {
                    let mut keep_listening = true;
                    let update_result = entity.update(cx, |this, cx| {
                        if this.workspace_context_generation != generation {
                            keep_listening = false;
                            return;
                        }
                        if this.ui_state.sidebar.active_authority() != authority
                            || !this.sessions_loaded
                        {
                            this.remote_reads.workspace_contexts.finished();
                            this.workspace_context_task = None;
                            settled = true;
                            keep_listening = false;
                            return;
                        }
                        match message {
                            WorkspaceContextRefreshMessage::WorkspacesLoaded {
                                workspaces,
                                branches,
                            } => {
                                // This refresh may have been captured before an
                                // optimistic project deletion, so its snapshot
                                // must not resurrect the removed rows.
                                let workspaces =
                                    if this.optimistically_removed_project_ids.is_empty() {
                                        workspaces
                                    } else {
                                        workspaces
                                            .into_iter()
                                            .filter(|(project, _)| {
                                                !this
                                                    .optimistically_removed_project_ids
                                                    .contains(project.id.as_str())
                                            })
                                            .collect()
                                    };
                                let workspaces_changed = this.workspaces != workspaces;
                                this.workspaces = workspaces;
                                let before_contexts = this.workspace_contexts.clone();
                                this.workspace_contexts.retain(|workspace_id, _| {
                                    this.workspaces
                                        .iter()
                                        .any(|(_, workspace)| workspace.id.as_str() == workspace_id)
                                });
                                this.seed_workspace_contexts_from_overview_branches(&branches);
                                let contexts_changed = this.workspace_contexts != before_contexts;
                                this.reconcile_sidebar_state();
                                if workspaces_changed {
                                    this.publish_sidebar_invalidation();
                                    this.notify_forge_hub_workspaces_changed(cx);
                                }
                                if workspaces_changed || contexts_changed {
                                    this.sync_unified_right_workbench_snapshot(cx);
                                    cx.notify();
                                }
                            }
                            WorkspaceContextRefreshMessage::ContextReady {
                                workspace_id,
                                context,
                            } => {
                                if this
                                    .workspaces
                                    .iter()
                                    .any(|(_, workspace)| workspace.id.as_str() == workspace_id)
                                    && this.workspace_contexts.get(&workspace_id) != Some(&context)
                                {
                                    this.workspace_contexts.insert(workspace_id, context);
                                    this.reconcile_sidebar_state();
                                    this.sync_unified_right_workbench_snapshot(cx);
                                    cx.notify();
                                }
                            }
                            WorkspaceContextRefreshMessage::Finished { targets } => {
                                settled = true;
                                keep_listening = false;
                                this.remote_reads.workspace_contexts.finished();
                                this.workspace_context_task = None;
                                let before_len = this.workspace_contexts.len();
                                this.workspace_contexts.retain(|workspace_id, _| {
                                    this.workspaces
                                        .iter()
                                        .any(|(_, workspace)| workspace.id.as_str() == workspace_id)
                                });
                                let pruned = this.workspace_contexts.len() != before_len;
                                this.remote_reads
                                    .workspace_contexts
                                    .record(&targets, &newest);
                                this.reconcile_sidebar_state();
                                let workspaces = &this.workspaces;
                                this.remote_reads.workspace_contexts.retain(|id| {
                                    workspaces
                                        .iter()
                                        .any(|(_, workspace)| workspace.id.as_str() == id)
                                });
                                // Workspaces that went stale while this read was in flight
                                // are read next, once the interval allows.
                                if this.remote_reads.workspace_contexts.take_pending() {
                                    this.refresh_workspace_contexts_after_overview(cx);
                                }
                                if pruned {
                                    this.sync_unified_right_workbench_snapshot(cx);
                                    cx.notify();
                                }
                            }
                            WorkspaceContextRefreshMessage::Failed(error) => {
                                settled = true;
                                keep_listening = false;
                                this.remote_reads.workspace_contexts.finished();
                                this.workspace_context_task = None;
                                let next_error = Some(format!(
                                    "Workspace context refresh failed: {}: {}",
                                    error.code, error.message
                                ));
                                let mut should_notify = false;
                                if this.runtime_note_error != next_error {
                                    this.runtime_note_error = next_error;
                                    should_notify = true;
                                }
                                let workspaces = &this.workspaces;
                                this.remote_reads.workspace_contexts.retain(|id| {
                                    workspaces
                                        .iter()
                                        .any(|(_, workspace)| workspace.id.as_str() == id)
                                });
                                if this.remote_reads.workspace_contexts.take_pending() {
                                    this.refresh_workspace_contexts_after_overview(cx);
                                }
                                if should_notify {
                                    cx.notify();
                                }
                            }
                        }
                    });
                    if update_result.is_err() || !keep_listening {
                        return;
                    }
                }
                let runner_outcome = runner.await;
                if settled {
                    return;
                }
                let _ = entity.update(cx, |this, cx| {
                    if this.workspace_context_generation != generation {
                        return;
                    }
                    this.remote_reads.workspace_contexts.finished();
                    if this.ui_state.sidebar.active_authority() != authority
                        || !this.sessions_loaded
                    {
                        return;
                    }
                    this.workspace_context_task = None;
                    let mut should_notify = false;
                    if let Err(error) = runner_outcome {
                        let next_error = Some(format!("Workspace context task failed: {error}"));
                        if this.runtime_note_error != next_error {
                            this.runtime_note_error = next_error;
                            should_notify = true;
                        }
                    }
                    let workspaces = &this.workspaces;
                    this.remote_reads.workspace_contexts.retain(|id| {
                        workspaces
                            .iter()
                            .any(|(_, workspace)| workspace.id.as_str() == id)
                    });
                    if this.remote_reads.workspace_contexts.take_pending() {
                        this.refresh_workspace_contexts_after_overview(cx);
                    }
                    if should_notify {
                        cx.notify();
                    }
                });
            },
        ));
    }

    /// Read the authoritative runtime catalogue, superseding any pending retry.
    pub(in crate::app) fn load_agent_runtime_catalog(&mut self, cx: &mut Context<Self>) {
        // A fresh request is newer than the retry it may find scheduled: the
        // retry answers the same question, so cancel it and let this read
        // re-arm the one retry if it fails.
        self.agent_catalog_retry_pending = false;
        self.agent_catalog_retry_task = None;
        self.load_agent_runtime_catalog_inner(cx);
    }

    /// The shared read used by a fresh request and by its one retry.
    pub(in crate::app) fn load_agent_runtime_catalog_inner(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.agent_catalog_generation = self.agent_catalog_generation.wrapping_add(1);
        let generation = self.agent_catalog_generation;
        let shared_agent = self
            .shared_workflow
            .as_ref()
            .map(|workflow| workflow.agent.clone());
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            if let Some(shared_agent) = shared_agent {
                shared_agent.list_runtime_options().await
            } else {
                backend.agent().list_runtime_options().await
            }
        });
        self.agent_catalog_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let retry_entity = entity.clone();
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    if this.agent_catalog_generation != generation {
                        return;
                    }
                    let mut should_notify = false;
                    match outcome {
                        Ok(Ok(catalog)) => {
                            this.agent_catalog_retry_pending = false;
                            this.agent_catalog_retry_task = None;
                            let catalog_changed = this.runtime_catalog_is_provisional
                                || this
                                    .runtime_catalog
                                    .as_deref()
                                    .is_none_or(|existing| existing != &catalog);
                            if catalog_changed {
                                this.runtime_catalog = Some(Arc::new(catalog));
                                this.runtime_catalog_is_provisional = false;
                                should_notify = true;
                            }
                            if this.new_session_runtime_selection_provisional {
                                this.new_session_runtime_selection = None;
                                this.new_session_runtime_selection_provisional = false;
                                should_notify = true;
                            }
                            if this.reconcile_new_session_runtime_selection() {
                                should_notify = true;
                                if this.new_session_open {
                                    this.refresh_active_suggestions(ComposerTarget::NewSession, cx);
                                }
                            }
                        }
                        Ok(Err(error)) => {
                            let next_error = Some(format!(
                                "Runtime catalog unavailable ({}: {})",
                                error.code, error.message
                            ));
                            if this.runtime_note_error != next_error {
                                this.runtime_note_error = next_error;
                                should_notify = true;
                            }
                            this.schedule_agent_catalog_retry(retry_entity, cx);
                        }
                        Err(error) => {
                            let next_error = Some(format!("Runtime catalog task failed: {error}"));
                            if this.runtime_note_error != next_error {
                                this.runtime_note_error = next_error;
                                should_notify = true;
                            }
                            this.schedule_agent_catalog_retry(retry_entity, cx);
                        }
                    }
                    if should_notify {
                        cx.notify();
                    }
                });
            },
        ));
    }

    /// Retry a failed catalogue read once, after the startup work beside it has
    /// had a moment to settle.
    ///
    /// One retry only, and a fresh request clears the flag first: a transient
    /// failure heals, while a backend that cannot answer at all cannot keep the
    /// shell reading in a loop.
    pub(in crate::app) fn schedule_agent_catalog_retry(
        &mut self,
        entity: WeakEntity<Self>,
        cx: &mut Context<Self>,
    ) {
        if self.agent_catalog_retry_pending {
            return;
        }
        self.agent_catalog_retry_pending = true;
        self.agent_catalog_retry_task = Some(cx.spawn(async move |_, cx: &mut gpui::AsyncApp| {
            cx.background_executor()
                .timer(AGENT_CATALOG_RETRY_BACKOFF)
                .await;
            let _ = entity.update(cx, |this, cx| {
                this.load_agent_runtime_catalog_inner(cx);
            });
        }));
    }

    /// Keeps the new-session page honest about a download it is waiting on.
    ///
    /// The bootstrap publishes a provider change after each Agent it prepares,
    /// which reloads this catalogue; this loop is the backstop for the event
    /// that never arrives. It runs only while the page is open and some visible
    /// Agent is downloading, so a workbench that is not waiting on one pays
    /// nothing, and it stops by itself the moment the wait is over.
    pub(in crate::app) fn watch_new_session_agent_downloads(&mut self, cx: &mut Context<Self>) {
        if self.new_session_agent_download_task.is_some() {
            return;
        }
        if !self.new_session_open
            || !self
                .agent_snapshots
                .iter()
                .any(is_new_session_agent_downloading)
        {
            return;
        }
        self.new_session_agent_download_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| loop {
                cx.background_executor()
                    .timer(NEW_SESSION_AGENT_DOWNLOAD_POLL)
                    .await;
                let Ok(waiting) = entity.update(cx, |this, cx| {
                    if !this.new_session_open
                        || !this
                            .agent_snapshots
                            .iter()
                            .any(is_new_session_agent_downloading)
                    {
                        this.new_session_agent_download_task = None;
                        return false;
                    }
                    // A read already on its way answers this tick, and starting
                    // another would cancel it: the catalogue numbers its reads
                    // and keeps only the newest answer, so a slow backend polled
                    // on this cadence would restart its own read forever.
                    let read_in_flight = this
                        .agent_catalog_task
                        .as_ref()
                        .is_some_and(|task| !task.is_ready());
                    if !read_in_flight {
                        this.load_agent_configured_catalog(cx);
                    }
                    true
                }) else {
                    break;
                };
                if !waiting {
                    break;
                }
            },
        ));
    }

    pub(in crate::app) fn reconcile_new_session_runtime_selection(&mut self) -> bool {
        let Some(catalog) = self.runtime_catalog.as_ref() else {
            return false;
        };
        let preferred = self
            .new_session_agent_id
            .as_ref()
            .and_then(|agent_id| self.preferred_new_session_runtime_for_agent(agent_id));
        let provisional_pending_auth_source = self.runtime_catalog_is_provisional
            && preferred.as_ref().is_some_and(|selection| {
                self.new_session_agent_id.as_ref() == Some(&selection.agent_id)
                    && matches!(
                        selection.auth_source,
                        RuntimeAuthSource::AgentAccount { .. }
                            | RuntimeAuthSource::ModelRoute { .. }
                    )
                    && !catalog_has_runtime_selection(catalog, selection)
            });
        let selection = if provisional_pending_auth_source {
            preferred.clone()
        } else {
            new_session_runtime_selection_for_agent(
                catalog,
                self.new_session_agent_id.as_ref(),
                preferred.as_ref(),
            )
        };
        if !self.runtime_catalog_is_provisional
            && self.new_session_open
            && let (Some(preferred), Some(effective)) = (preferred.as_ref(), selection.as_ref())
        {
            self.queue_runtime_config_degradation_notices_once(
                &format!("new-session:{}", preferred.agent_id.as_str()),
                preferred,
                effective,
            );
        }
        let changed = self.set_new_session_runtime_selection(selection);
        if self.runtime_catalog_is_provisional {
            self.new_session_runtime_selection_provisional =
                self.new_session_runtime_selection.is_some();
        }
        // The Agent id is assigned before the catalog resolves its selection.
        // Now that both are known, the remembered transport can be checked
        // against the Agent and profile actually on the page. The id is cloned
        // because the check needs `&mut self` for its fallback write.
        let agent_id = self.new_session_agent_id.clone();
        self.reconcile_new_session_transport(agent_id.as_ref());
        changed
    }

    pub(in crate::app) fn preferred_new_session_runtime_for_agent(
        &self,
        agent_id: &AgentId,
    ) -> Option<SessionRuntimeSelection> {
        if let Some(default) = self
            .ui_state
            .composer
            .default_runtime_selection
            .as_ref()
            .filter(|selection| &selection.agent_id == agent_id)
        {
            return Some(default.clone());
        }
        let selected_runtime = self.selected_runtime_selection();
        let draft = (!self.new_session_runtime_selection_provisional)
            .then_some(self.new_session_runtime_selection.as_ref())
            .flatten();
        new_session_runtime_preference_for_agent(
            agent_id,
            draft,
            &self.ui_state.composer.runtime_selections_by_agent,
            selected_runtime.as_ref(),
        )
        .or_else(|| {
            self.ui_state
                .composer
                .fallback_runtime_selection_for_agent(agent_id)
                .cloned()
        })
    }

    pub(in crate::app) fn set_new_session_runtime_selection(
        &mut self,
        selection: Option<SessionRuntimeSelection>,
    ) -> bool {
        let changed = self.new_session_runtime_selection != selection;
        self.new_session_runtime_selection = selection;
        self.new_session_runtime_selection_provisional = false;
        changed
    }

    pub(in crate::app) fn remember_runtime_selection(
        &mut self,
        selection: &SessionRuntimeSelection,
    ) {
        self.runtime_preference_write_fence
            .begin(&selection.agent_id);
        let selection = persisted_runtime_selection(self.runtime_catalog.as_deref(), selection);
        let default_changed = self.ui_state.composer.default_runtime_selection.as_ref()
            != Some(&selection)
            || self.ui_state.composer.last_used_runtime_selection.as_ref() != Some(&selection);
        self.ui_state.composer.default_runtime_selection = Some(selection.clone());
        self.ui_state.composer.last_used_runtime_selection = Some(selection.clone());
        self.persist_runtime_selection(&selection);
        if default_changed {
            self.queue_ui_state();
        }
    }

    pub(in crate::app) fn remember_runtime_selection_if_current(
        &mut self,
        selection: &SessionRuntimeSelection,
        epoch: u64,
    ) {
        if self
            .runtime_preference_write_fence
            .is_current(&selection.agent_id, epoch)
        {
            let selection = persisted_runtime_selection(self.runtime_catalog.as_deref(), selection);
            let default_changed = self.ui_state.composer.default_runtime_selection.as_ref()
                != Some(&selection)
                || self.ui_state.composer.last_used_runtime_selection.as_ref() != Some(&selection);
            self.ui_state.composer.default_runtime_selection = Some(selection.clone());
            self.ui_state.composer.last_used_runtime_selection = Some(selection.clone());
            self.persist_runtime_selection(&selection);
            if default_changed {
                self.queue_ui_state();
            }
        }
    }

    pub(in crate::app) fn persist_runtime_selection(
        &mut self,
        selection: &SessionRuntimeSelection,
    ) {
        let selection = persisted_runtime_selection(self.runtime_catalog.as_deref(), selection);
        let mut changed = false;
        let selections_by_agent = &mut self.ui_state.composer.runtime_selections_by_agent;
        if selections_by_agent.get(&selection.agent_id) != Some(&selection) {
            selections_by_agent.insert(selection.agent_id.clone(), selection.clone());
            changed = true;
        }
        let selections_by_model = &mut self.ui_state.composer.runtime_selections_by_model;
        if let Some(existing) = selections_by_model
            .iter_mut()
            .find(|existing| runtime_selection_identity_matches(existing, &selection))
        {
            if *existing != selection {
                *existing = selection;
                changed = true;
            }
        } else {
            if selections_by_model.len() >= RUNTIME_SELECTION_PREFERENCE_LIMIT {
                selections_by_model.remove(0);
            }
            selections_by_model.push(selection);
            changed = true;
        }
        if changed {
            self.queue_ui_state();
        }
    }

    pub(in crate::app) fn reconcile_sidebar_state(&mut self) {
        // After an authority switch `reset_authority_state` clears `workspaces`
        // and sets `sessions_loaded = false` until the destination authority's
        // first `load_agent_overview` returns. A live session event arriving in
        // that window must not reconcile the restored sidebar arrangement
        // against an empty workspace list and wipe project order, folders, and
        // placements.
        if !self.sessions_loaded && self.workspaces.is_empty() {
            self.invalidate_sidebar_projection_cache();
            return;
        }
        let root_session_ids = self
            .sessions
            .iter()
            .map(|session| session.id.as_str().to_string())
            .collect::<BTreeSet<_>>();
        // The overview is authoritative for navigation roots only. Persisted
        // group members and queued drafts can precede their ownership pages.
        // Only an explicit deletion may discard their local session state.
        let mut valid_session_ids = root_session_ids.clone();
        valid_session_ids.extend(self.delegated_sessions.keys().cloned());
        valid_session_ids.extend(self.delegated_tree.keys().cloned());
        valid_session_ids.extend(self.side_chat_sessions_by_id.keys().cloned());
        valid_session_ids.extend(self.ui_state.session.side_chat_sessions.values().cloned());
        valid_session_ids.extend(
            self.ui_state
                .sidebar
                .organization
                .groups
                .values()
                .flat_map(|group| group.member_session_ids.iter().cloned()),
        );
        valid_session_ids.extend(
            self.composer_queue
                .iter()
                .map(|message| message.session_id.to_string()),
        );
        valid_session_ids.extend(self.composer_drafts.drafts.keys().cloned());
        valid_session_ids.extend(self.pending_agent_turn_session_ids.iter().cloned());
        valid_session_ids.extend(self.pending_session_restore_ids.iter().cloned());
        valid_session_ids.extend(self.auto_continue_session_ids.iter().cloned());
        valid_session_ids.retain(|id| !self.session_hidden_from_sidebar(id));
        self.restore_ad_hoc_pane_layout();
        self.prune_ad_hoc_pane_layout();
        let mut seen = BTreeSet::new();
        self.sidebar_state
            .row_order
            .retain(|id| root_session_ids.contains(id) && seen.insert(id.clone()));
        self.sidebar_state
            .pinned_ids
            .retain(|id| valid_session_ids.contains(id));
        self.sidebar_state
            .selected_ids
            .retain(|id| valid_session_ids.contains(id));
        self.pending_agent_turn_session_ids
            .retain(|id| valid_session_ids.contains(id));
        let settled_turn_control_ids: Vec<String> = self
            .session_active_controls
            .keys()
            .filter(|id| {
                self.registered_session(id.as_str()).is_some_and(|session| {
                    !session_can_hold_turn_scoped_control(
                        session,
                        self.sidebar_session_row_state(session),
                    )
                })
            })
            .cloned()
            .collect();
        for id in settled_turn_control_ids {
            self.clear_turn_scoped_active_controls(&id);
        }
        self.session_active_controls
            .retain(|id, controls| valid_session_ids.contains(id) && !controls.is_empty());
        self.notified_timeline_sequences
            .retain(|id, _| valid_session_ids.contains(id));
        self.unread_completion_watermarks
            .retain(|id, _| valid_session_ids.contains(id));
        self.composer_queue
            .retain(|message| valid_session_ids.contains(message.session_id.as_str()));
        self.composer_queue_manual_session_ids
            .retain(|id| valid_session_ids.contains(id));
        self.composer_queue_paused_session_ids
            .retain(|id| valid_session_ids.contains(id));
        self.composer_queue_edit_paused_session_ids
            .retain(|id| valid_session_ids.contains(id));
        self.composer_queue_ready_after_continuation_session_ids
            .retain(|id| valid_session_ids.contains(id));
        self.composer_queue_interrupted_session_ids
            .retain(|id| valid_session_ids.contains(id));
        self.composer_queue_steering_dispatches
            .retain(|id, _| valid_session_ids.contains(id));
        if self.composer_queue_editing_id.is_some_and(|editing_id| {
            !self
                .composer_queue
                .iter()
                .any(|message| message.id == editing_id)
        }) {
            self.composer_queue_editing_id = None;
            self.composer_queue_edit_attachments.clear();
            self.composer_queue_edit_geometry.input_bounds = None;
        }
        if self.composer_queue_edit_in_composer.is_some_and(|edit| {
            !self
                .composer_queue
                .iter()
                .any(|message| message.id == edit.message_id)
        }) {
            // The lifted message is gone; the composer text becomes a normal
            // draft again instead of rewriting a vanished queue entry.
            self.composer_queue_edit_in_composer = None;
        }
        self.auto_continue_session_ids
            .retain(|id| valid_session_ids.contains(id));
        self.auto_continue_paused_session_ids
            .retain(|id| valid_session_ids.contains(id));
        self.auto_continue_paused_turn_session_ids
            .retain(|id| valid_session_ids.contains(id));
        self.auto_continue_stopped_session_ids
            .retain(|id| valid_session_ids.contains(id));
        self.auto_continue_handled_turns
            .retain(|id, _| valid_session_ids.contains(id));
        self.auto_continue_turn_statuses
            .retain(|id, _| valid_session_ids.contains(id));
        self.auto_continue_probe_tasks
            .retain(|id, _| valid_session_ids.contains(id));
        self.auto_continue_countdowns
            .retain(|id, _| valid_session_ids.contains(id));
        self.auto_continue_countdown_tasks
            .retain(|id, _| valid_session_ids.contains(id));
        self.agent_turn_pending = self
            .selected_session_id
            .as_ref()
            .is_some_and(|id| self.pending_agent_turn_session_ids.contains(id.as_str()));

        let valid_project_ids = self
            .workspaces
            .iter()
            .filter(|(_, workspace)| !self.is_bot_home_workspace_record(workspace))
            .map(|(project, _)| project.id.as_str().to_string())
            .collect::<BTreeSet<_>>();
        self.auto_continue_default_project_ids
            .retain(|id| valid_project_ids.contains(id));
        let mut seen = BTreeSet::new();
        self.ui_state
            .sidebar
            .project_order
            .retain(|id| valid_project_ids.contains(id) && seen.insert(id.clone()));
        self.sidebar_state
            .collapsed_ids
            .retain(|id| valid_project_ids.contains(id));
        self.ui_state
            .sidebar
            .project_location_preferences
            .retain(|id, _| valid_project_ids.contains(id));
        if let Some(snapshot) = self.collapsed_project_restore.as_mut() {
            snapshot.retain(|id| valid_project_ids.contains(id));
        }
        let valid_workspace_ids = self
            .workspaces
            .iter()
            .filter(|(_, workspace)| !self.is_bot_home_workspace_record(workspace))
            .map(|(_, workspace)| workspace.id.as_str().to_string())
            .collect::<BTreeSet<_>>();
        self.ui_state
            .sidebar
            .collapsed_workspace_ids
            .retain(|id| valid_workspace_ids.contains(id));
        self.ui_state
            .sidebar
            .workspace_order
            .retain(|project_id, ids| {
                if !valid_project_ids.contains(project_id) {
                    return false;
                }
                ids.retain(|id| valid_workspace_ids.contains(id));
                !ids.is_empty()
            });
        let mut ordered_project_ids = self.ui_state.sidebar.project_order.clone();
        ordered_project_ids.extend(
            self.workspaces
                .iter()
                .filter(|(_, workspace)| !self.is_bot_home_workspace_record(workspace))
                .map(|(project, _)| project.id.as_str().to_string()),
        );
        complete_string_order(
            &mut ordered_project_ids,
            valid_project_ids.iter().cloned().collect(),
        );
        // The tree stores placements, not a sort. Aligning them to a field
        // sort would turn a view choice into a manual arrangement, so
        // reconciliation always follows the manual band.
        let mut ordered_session_projects =
            self.ordered_sidebar_session_projects_by(SidebarSessionSort::Manual);
        if !self.pending_session_restore_ids.is_empty() {
            let present = ordered_session_projects
                .iter()
                .map(|(session_id, _)| session_id.as_str())
                .collect::<BTreeSet<_>>();
            let mut extra = Vec::new();
            for restoring_id in &self.pending_session_restore_ids {
                if present.contains(restoring_id.as_str()) {
                    continue;
                }
                let project_id = self
                    .archived_sessions
                    .as_ref()
                    .and_then(|list| list.iter().find(|s| s.id.as_str() == restoring_id))
                    .map(|s| s.project_id.as_str().to_string())
                    .or_else(|| {
                        self.ui_state
                            .sidebar
                            .organization
                            .parent_of(&SidebarOrganizationItem::Session(restoring_id.clone()))
                            .and_then(|folder_id| {
                                self.ui_state
                                    .sidebar
                                    .organization
                                    .folder(&folder_id)
                                    .and_then(|folder| folder.project_id.clone())
                            })
                    });
                if let Some(project_id) = project_id
                    && valid_project_ids.contains(&project_id)
                {
                    extra.push((restoring_id.clone(), project_id));
                }
            }
            ordered_session_projects.extend(extra);
        }
        self.ui_state
            .sidebar
            .organization
            .reconcile_with_group_members_and_pins(
                &ordered_project_ids,
                &ordered_session_projects,
                &valid_session_ids,
                &self.sidebar_state.pinned_ids,
            );
        let valid_group_ids = self
            .ui_state
            .sidebar
            .organization
            .groups
            .keys()
            .cloned()
            .collect::<BTreeSet<_>>();
        self.sidebar_move_selected_items.retain(|item| match item {
            SidebarOrganizationItem::Project(id) => valid_project_ids.contains(id),
            SidebarOrganizationItem::Session(id) => valid_session_ids.contains(id),
            SidebarOrganizationItem::Group(id) => valid_group_ids.contains(id),
            SidebarOrganizationItem::Folder(_) => false,
        });
        if self
            .sidebar_move_selection_anchor
            .as_ref()
            .is_some_and(|anchor| !self.sidebar_move_selected_items.contains(anchor))
        {
            self.sidebar_move_selection_anchor = None;
        }
        let rename_target_is_stale =
            self.sidebar_rename_target
                .as_ref()
                .is_some_and(|target| match target {
                    SidebarRenameTarget::Session(id) | SidebarRenameTarget::TitleSession(id) => {
                        !valid_session_ids.contains(id.as_str())
                    }
                    SidebarRenameTarget::Project(id) => {
                        !self.workspaces.iter().any(|(project, _)| &project.id == id)
                    }
                    SidebarRenameTarget::Folder(id) => {
                        !self.ui_state.sidebar.organization.folders.contains_key(id)
                    }
                    SidebarRenameTarget::Group(id) => {
                        !self.ui_state.sidebar.organization.groups.contains_key(id)
                    }
                });
        if rename_target_is_stale {
            self.sidebar_rename_target = None;
            self.sidebar_rename_error = None;
        }
        let archives_changed = self.apply_sidebar_scheduled_archives(unix_timestamp_ms());
        self.invalidate_sidebar_projection_cache();
        if archives_changed {
            self.publish_sidebar_invalidation();
        }
    }

    pub(in crate::app) fn apply_sidebar_scheduled_archives(&mut self, now_ms: i64) -> bool {
        let changed = self.ui_state.sidebar.organization.apply_scheduled_archives(
            &self.sessions,
            &self.sidebar_state.pinned_ids,
            now_ms,
        );
        if changed {
            self.invalidate_sidebar_projection_cache();
            self.queue_ui_state();
        }
        changed
    }

    /// While a freshly created session is still awaiting its seeded or
    /// Agent-supplied title, snapshots carrying only the manager's default
    /// fallback title must not clobber the optimistic prompt-derived title
    /// the sidebar is already showing. `seed_auto_title` and ACP
    /// `session_info_update` broadcasts carry non-fallback titles and pass
    /// through unchanged; the first such authoritative update releases the
    /// recorded optimistic title so later manual renames and Agent titles
    /// always win. The optimistic row itself is also a non-fallback snapshot,
    /// but it is a fresh insert for a session the backend has never reported
    /// — releasing there would drop the record before the fallback ever
    /// arrives, so only snapshots that update an already-known row release it.
    pub(in crate::app) fn reconcile_pending_new_session_title(
        &mut self,
        mut session: AgentSession,
    ) -> AgentSession {
        // A session waiting for its scheduled message is named after that
        // message, not after the manager's placeholder, for as long as the send
        // stays in the queue. The name is answered from the queue on every
        // snapshot, so a restart — which forgets everything but the queue —
        // restores it too.
        if let Some(title) = self.pending_scheduled_session_title(&session) {
            session.title = title;
            return session;
        }
        let is_fallback = session.title == agent_session_fallback_title(&session.agent_id);
        let known_row = self.registered_session(session.id.as_str()).is_some();
        if !is_fallback {
            // An authoritative update (the seeded prompt title or an
            // Agent-supplied title) releases the record. The optimistic
            // new-session row is the first non-fallback snapshot for its id
            // and arrives as a fresh insert; releasing there would drop the
            // record before the manager's fallback snapshot ever arrives.
            if known_row {
                self.pending_new_session_titles.remove(session.id.as_str());
            }
            return session;
        }
        if let Some(optimistic_title) = self
            .pending_new_session_titles
            .get(session.id.as_str())
            .cloned()
        {
            session.title = optimistic_title;
            return session;
        }
        // Nothing optimistic was recorded — the row predates this window, or
        // it was created without a first message. The reader's own draft is the
        // last name available, and `<agent> session` is never one worth
        // showing. The borrowed name is remembered so a later list read, which
        // answers with the placeholder again, keeps wearing it instead of
        // flipping the row back.
        if let Some(typed) = self.typed_session_title(&session) {
            self.pending_new_session_titles
                .insert(session.id.as_str().to_string(), typed.clone());
            session.title = typed;
        }
        session
    }

    /// The name the reader's own writing gives `session`, when it has one.
    ///
    /// Neither an unsent draft nor a queued send is authoritative, but both are
    /// what the reader wrote, so either names the row better than the manager's
    /// `<agent> session` placeholder. It is only ever consulted for a row that
    /// still carries that placeholder: a name an Agent supplied is a real title
    /// and wins over anything left in a textarea.
    pub(in crate::app) fn typed_session_title(&self, session: &AgentSession) -> Option<String> {
        if session.title != agent_session_fallback_title(&session.agent_id) {
            return None;
        }
        let session_id = session.id.as_str();
        if let Some(draft) = self.composer_drafts.get(session_id)
            && let Some(title) = normalize_agent_session_title(draft.content.text())
        {
            return Some(title);
        }
        self.composer_queue
            .iter()
            .filter(|message| message.session_id.as_str() == session_id)
            .find_map(|message| {
                session_title_from_first_message(&message.text, &message.attachments)
            })
    }

    /// Keeps a terminal link the client already knows about.
    ///
    /// A snapshot is one row read at one moment, and the terminal facts are
    /// loaded beside it. A snapshot that arrives without them is not the
    /// authority saying the link is gone — the link cannot be removed, a session
    /// is either terminal-mode or not — so replacing a known link with nothing
    /// only makes the page forget which PTY it was drawing. Retaining it keeps
    /// the row honest and is a no-op for every ACP session.
    pub(in crate::app) fn retain_known_terminal_link(
        &self,
        mut session: AgentSession,
    ) -> AgentSession {
        if session.terminal.is_some() || !session.is_terminal() {
            return session;
        }
        let known = self
            .registered_session(session.id.as_str())
            .and_then(|existing| existing.terminal.clone());
        if known.is_some() {
            session.terminal = known;
        }
        session
    }

    pub(in crate::app) fn upsert_session_snapshot(&mut self, session: AgentSession) {
        if self.session_hidden_from_sidebar(session.id.as_str())
            || self
                .optimistically_removed_project_ids
                .contains(session.project_id.as_str())
        {
            return;
        }
        // A snapshot can be the first account of another client's archive, and
        // the sidebar is not where an archived session lives: the authoritative
        // root list stands under the same rule. Without this the row the TUI
        // archived stayed drawn here with an "Archived" badge, because a live
        // snapshot is the one row source that never consulted `archived_at_ms`.
        // Dropping the row also drops the state that parked it — a queued send
        // or a probe for a session that can no longer take one — so the row
        // leaves exactly as the reader's own archive leaves it. The runtime's
        // session bridge publishes the sidebar invalidation for the broadcast
        // that carried the archive, so remote clients are told from the same
        // event rather than from this teardown.
        if !session_belongs_on_sidebar(&session) {
            // Archived Bot direct topics stay browsable inside the Bots sidebar
            // (`Archived (N)`), so live snapshots of them must not tear down
            // the open Bot timeline or trigger the Projects New Session home.
            if self.is_bot_session_record(&session) {
                self.bot_shell.sync_home_session_snapshot(&session);
                if let Some(existing) = self.sessions.iter_mut().find(|s| s.id == session.id) {
                    existing.archived_at_ms = session.archived_at_ms;
                    existing.updated_at_ms = session.updated_at_ms;
                }
                return;
            }
            if self.has_tracked_session_row(session.id.as_str()) {
                self.forget_session_row(session.id.as_str());
                self.reconcile_sidebar_state();
                self.queue_ui_state();
            }
            return;
        }
        let session = self.retain_known_terminal_link(session);
        let session = self.reconcile_pending_new_session_title(session);
        // The snapshot is the authority's own account of the turn a local
        // dispatch asked for, so it is what answers the optimistic flag.
        self.reconcile_pending_agent_turn(&session);
        // The stall clock follows the turn rather than the client that started
        // it: another client's running session is watched from the snapshot
        // that admits it, and a turn that has ended stops being watched.
        self.reconcile_turn_stall_watch(&session);
        let delegated = (self.delegated_sessions.contains_key(session.id.as_str())
            && !self.sessions.iter().any(|root| root.id == session.id))
            || self
                .delegated_tree
                .get(session.id.as_str())
                .is_some_and(|node| node.parent_session_ref.is_some());
        let previous_session = self.registered_session(session.id.as_str());
        let sidebar_changed = session_snapshot_sidebar_changed(previous_session, &session);
        let previous_revision =
            previous_session.map(|existing| (existing.state, existing.updated_at_ms));
        let project_default = self.project_auto_continue_enabled(&session.project_id);
        let auto_continue_enabled = self
            .ui_state
            .session
            .auto_continue_session_overrides
            .get(session.id.as_str())
            .copied()
            .unwrap_or(!delegated && project_default);
        if let Some((existing_state, existing_updated_at_ms)) = previous_revision
            && (existing_state != session.state || existing_updated_at_ms != session.updated_at_ms)
        {
            self.auto_continue_probe_attempts
                .remove(session.id.as_str());
            self.auto_continue_turn_statuses.remove(session.id.as_str());
            self.auto_continue_probe_tasks.remove(session.id.as_str());
            self.cancel_auto_continue_countdown(&session.id);
            // A turn that starts after the reader stopped one is a different
            // turn: the stop held back the continuation of the one before it,
            // not of this one. Guard against two races that can produce an
            // `Idle -> Running` snapshot for the turn the reader just stopped:
            // (1) the send was still pending locally when Stop ran, so the
            //     first `Running` snapshot arrives after the pause was recorded;
            // (2) an out-of-order `Running` snapshot with an older timestamp
            //     arrives after `interrupt()` already installed `Idle`.
            if session_snapshot_starts_a_turn(existing_state, session.state)
                && !self.session_turn_pending(&session.id)
                && session.updated_at_ms >= existing_updated_at_ms
            {
                self.auto_continue_paused_turn_session_ids
                    .remove(session.id.as_str());
                self.lift_auto_continue_stop(session.id.as_str());
            }
            // The completion probe for the superseded revision can no longer
            // answer for this one. Re-arm a waiting auto-send queue so the
            // next frame probes the current revision instead of stranding it
            // on an unobserved turn boundary.
            self.mark_composer_queue_for_recheck(&session.id);
        }
        if auto_continue_enabled {
            self.auto_continue_session_ids
                .insert(session.id.as_str().to_string());
        } else {
            self.auto_continue_session_ids.remove(session.id.as_str());
        }
        if self.is_side_chat_session_id(session.id.as_str()) {
            self.sessions.retain(|root| root.id != session.id);
            self.side_chat_sessions_by_id
                .insert(session.id.as_str().to_string(), session);
            if sidebar_changed {
                self.invalidate_sidebar_projection_cache();
            }
            return;
        }
        if delegated {
            self.sessions.retain(|root| root.id != session.id);
            self.delegated_sessions
                .insert(session.id.as_str().to_string(), session);
        } else if let Some(existing) = self
            .sessions
            .iter_mut()
            .find(|existing| existing.id == session.id)
        {
            *existing = session;
        } else {
            self.sessions.insert(0, session);
        }
        if sidebar_changed {
            self.invalidate_sidebar_projection_cache();
        }
    }

    pub(in crate::app) fn session_turn_pending(&self, session_id: &VibexSessionId) -> bool {
        self.pending_agent_turn_session_ids
            .contains(session_id.as_str())
    }

    pub(in crate::app) fn set_session_turn_pending(
        &mut self,
        session_id: &VibexSessionId,
        pending: bool,
    ) {
        let was_pending = self
            .pending_agent_turn_session_ids
            .contains(session_id.as_str());
        if pending {
            self.pending_agent_turn_session_ids
                .insert(session_id.as_str().to_string());
            // The flag speaks for the dispatch that armed it, so it is pinned to
            // the revision the client held then: only a snapshot the authority
            // wrote afterwards can answer it, and a snapshot read before the
            // dispatch (or a pre-dispatch runtime preparation that bumps
            // `updated_at_ms` without persisting a new message) cannot be
            // mistaken for its settle.
            let revision = self.registered_session(session_id.as_str()).map_or(
                PendingAgentTurnRevision {
                    updated_at_ms: 0,
                    last_message_at_ms: 0,
                    started_from_settled: true,
                    awaits_running_admission: false,
                },
                PendingAgentTurnRevision::from_session,
            );
            self.pending_agent_turn_revisions
                .insert(session_id.as_str().to_string(), revision);
            self.auto_continue_paused_turn_session_ids
                .remove(session_id.as_str());
            self.lift_auto_continue_stop(session_id.as_str());
            self.auto_continue_handled_turns.remove(session_id.as_str());
            self.auto_continue_probe_attempts
                .remove(session_id.as_str());
            self.auto_continue_turn_statuses.remove(session_id.as_str());
            self.auto_continue_probe_tasks.remove(session_id.as_str());
            self.cancel_auto_continue_countdown(session_id);
            // A dispatch is the turn's first output as far as silence goes: the
            // clock has to start at the send, not at whatever the previous turn
            // last produced.
            if !was_pending {
                self.start_turn_stall_watch(session_id.as_str());
            }
        } else {
            self.pending_agent_turn_session_ids
                .remove(session_id.as_str());
            self.pending_agent_turn_revisions
                .remove(session_id.as_str());
            self.clear_turn_stall_watch(session_id.as_str());
        }
        if self.selected_session_id.as_ref() == Some(session_id) {
            self.agent_turn_pending = pending;
            if !pending {
                self.agent_generation_stats = None;
            }
        }
        if was_pending != pending {
            self.invalidate_sidebar_projection_cache();
            self.publish_sidebar_invalidation();
        }
    }

    pub(in crate::app) fn session_turn_generation(&self, session_id: &VibexSessionId) -> u64 {
        self.session_turn_generations
            .get(session_id.as_str())
            .copied()
            .unwrap_or(0)
    }

    pub(in crate::app) fn begin_session_turn_generation(
        &mut self,
        session_id: &VibexSessionId,
    ) -> u64 {
        let entry = self
            .session_turn_generations
            .entry(session_id.as_str().to_string())
            .or_insert(0);
        *entry = entry.saturating_add(1);
        *entry
    }

    pub(in crate::app) fn mark_pending_turn_awaits_running_admission(
        &mut self,
        session_id: &VibexSessionId,
    ) {
        if let Some(revision) = self
            .pending_agent_turn_revisions
            .get_mut(session_id.as_str())
        {
            *revision = revision.awaiting_running_admission();
        }
    }

    /// Settles the optimistic local dispatch against an authoritative snapshot.
    ///
    /// A locally dispatched turn paints its row as running before the authority
    /// admits it, and that optimism is only answered by the authority's own
    /// settle. The flag is armed with the revision the dispatch started from, so
    /// a snapshot answers it only once the authority has moved past that
    /// revision. Without this the flag outlives the turn whenever the
    /// submission's own future is slower than the settle — collapsing a long
    /// turn's streamed rows is unbounded work — and the sidebar keeps painting a
    /// finished turn as running while the row's own state already reads idle.
    ///
    /// The revision is the whole answer, and it has to be: a settled snapshot
    /// the authority wrote after the dispatch *is* the turn's boundary whether or
    /// not this client ever happened to see the `Running` revision in between.
    /// Requiring an observed admission pinned the flag forever for a client that
    /// follows the sidebar projection rather than every snapshot (a fast turn, or
    /// a remote reader whose only settle is the list) — and because the flag is
    /// what holds the one global pre-send queue fence, one such session froze
    /// every other session's queued auto-sends with it.
    pub(in crate::app) fn reconcile_pending_agent_turn(&mut self, session: &AgentSession) -> bool {
        let key = session.id.as_str();
        if !self.pending_agent_turn_session_ids.contains(key) {
            return false;
        }
        if let Some(revision) = self.pending_agent_turn_revisions.get_mut(key) {
            revision.observe_snapshot(session);
        }
        let answered = pending_agent_turn_settled_by_snapshot(
            self.pending_agent_turn_revisions.get(key).copied(),
            session,
        );
        if answered {
            self.set_session_turn_pending(&session.id, false);
        }
        answered
    }

    /// Answers every armed optimistic dispatch against the rows on hand.
    ///
    /// An authoritative read replaces the whole list at once, so it never goes
    /// through [`Self::upsert_session_snapshot`] one row at a time; the flags a
    /// settle in that read answers still have to be released.
    pub(in crate::app) fn reconcile_pending_agent_turns(&mut self) {
        let armed = self
            .pending_agent_turn_session_ids
            .iter()
            .cloned()
            .collect::<Vec<_>>();
        for session_id in armed {
            let Some(session) = self.registered_session(&session_id).cloned() else {
                continue;
            };
            self.reconcile_pending_agent_turn(&session);
        }
    }

    /// Releases the optimistic dispatch flags of sessions whose submission
    /// never reached the provider.
    ///
    /// The flag exists to paint a locally dispatched turn as running before the
    /// authority admits it, and only an authoritative snapshot can normally
    /// answer it. A submission that failed or was cancelled before
    /// `dispatched_at_ms` is that same authority saying the turn never started:
    /// no snapshot will follow to release the flag, so the queue it holds would
    /// wait for a turn that does not exist.
    pub(in crate::app) fn release_unadmitted_turn_flags(&mut self, session_ids: &BTreeSet<String>) {
        if session_ids.is_empty() {
            return;
        }
        for session_id in session_ids {
            let Ok(session_id) = VibexSessionId::parse(session_id.clone()) else {
                continue;
            };
            if self.session_turn_pending(&session_id) {
                self.set_session_turn_pending(&session_id, false);
            }
            self.mark_composer_queue_for_recheck(&session_id);
        }
    }

    pub(in crate::app) fn release_initial_turn_interrupt_lock(&mut self, interrupted: bool) {
        if interrupted {
            self.agent_action_pending = false;
        }
    }

    pub(in crate::app) fn project_auto_continue_enabled(&self, project_id: &ProjectId) -> bool {
        self.project_auto_continue_enabled_for(project_id.as_str())
    }

    pub(in crate::app) fn project_auto_continue_enabled_for(&self, project_id: &str) -> bool {
        if self.auto_continue_default_project_ids.contains(project_id) {
            return true;
        }
        if self.auto_continue_disabled_project_ids.contains(project_id) {
            return false;
        }
        self.auto_continue_enabled_by_default
    }

    /// Whether automatic continuation is on for every project by default.
    pub(in crate::app) fn auto_continue_default_enabled(&self) -> bool {
        self.auto_continue_enabled_by_default
    }

    /// The settings switch: auto-continue becomes the default for every
    /// project, including the ones created from now on.
    ///
    /// The switch changes the default, not the rows: turning it on means
    /// every project, so the per-project opt-outs and opt-ins are cleared and
    /// every session that has no override of its own is turned on. Turning it
    /// off only removes the fallback, so a project or session the reader
    /// explicitly chose keeps that choice. An explicit session override is the
    /// reader's own decision about that row and survives either way, so
    /// flipping the switch never destroys a per-session choice.
    pub(in crate::app) fn set_auto_continue_default_enabled(
        &mut self,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        if self.auto_continue_enabled_by_default == enabled {
            return;
        }
        self.auto_continue_enabled_by_default = enabled;
        self.ui_state.session.auto_continue_enabled_by_default = enabled;
        if enabled {
            // "On for every project" has to mean what it says, so an earlier
            // per-project opt-out is gone: there is no default left for it to
            // opt out of. The opt-in list is dropped for the same reason —
            // those projects are now covered by the default.
            self.auto_continue_disabled_project_ids.clear();
            self.ui_state
                .session
                .auto_continue_disabled_project_ids
                .clear();
            self.auto_continue_default_project_ids.clear();
            self.ui_state.session.auto_continue_project_ids.clear();
        }
        let session_ids = self
            .sessions
            .iter()
            .chain(self.delegated_sessions.values())
            .map(|session| session.id.clone())
            .collect::<Vec<_>>();
        for session_id in session_ids {
            self.reconcile_auto_continue_for_session(&session_id, cx);
        }
        self.queue_ui_state();
        self.publish_sidebar_invalidation();
        cx.notify();
    }

    /// Re-derives one session's effective auto-continue from the defaults on
    /// hand, leaving an explicit session override alone.
    ///
    /// A session nobody overrode follows its project, which is what makes a
    /// project or shell-wide default reach the rows that were already open.
    pub(in crate::app) fn reconcile_auto_continue_for_session(
        &mut self,
        session_id: &VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        let Some(project_id) = self
            .registered_session(session_id.as_str())
            .map(|session| session.project_id.clone())
        else {
            return;
        };
        let delegated = self.is_delegated_child_session(session_id.as_str());
        let enabled = self
            .ui_state
            .session
            .auto_continue_session_overrides
            .get(session_id.as_str())
            .copied()
            .unwrap_or_else(|| !delegated && self.project_auto_continue_enabled(&project_id));
        self.apply_auto_continue_enabled(session_id, enabled, cx);
    }

    pub(in crate::app) fn set_project_auto_continue_enabled(
        &mut self,
        project_id: ProjectId,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        if enabled {
            self.auto_continue_default_project_ids
                .insert(project_id.as_str().to_string());
            self.auto_continue_disabled_project_ids
                .remove(project_id.as_str());
        } else {
            self.auto_continue_default_project_ids
                .remove(project_id.as_str());
            // The shell-wide default still says "on", so the project has to
            // record the reader's own decision rather than rely on the
            // absence of an opt-in.
            if self.auto_continue_enabled_by_default {
                self.auto_continue_disabled_project_ids
                    .insert(project_id.as_str().to_string());
            }
        }
        self.ui_state.session.auto_continue_project_ids =
            self.auto_continue_default_project_ids.clone();
        self.ui_state.session.auto_continue_disabled_project_ids =
            self.auto_continue_disabled_project_ids.clone();
        let session_ids = self
            .sessions
            .iter()
            .chain(self.delegated_sessions.values())
            .filter(|session| session.project_id.as_str() == project_id.as_str())
            .map(|session| session.id.clone())
            .collect::<Vec<_>>();
        for session_id in session_ids {
            self.reconcile_auto_continue_for_session(&session_id, cx);
        }
        self.queue_ui_state();
        self.publish_sidebar_invalidation();
        cx.notify();
    }

    pub(in crate::app) fn auto_continue_enabled(&self, session_id: &VibexSessionId) -> bool {
        self.auto_continue_enabled_for(session_id.as_str())
    }

    pub(in crate::app) fn auto_continue_enabled_for(&self, session_id: &str) -> bool {
        self.auto_continue_session_ids.contains(session_id)
    }

    pub(in crate::app) fn is_delegated_child_session(&self, session_id: &str) -> bool {
        (self.delegated_sessions.contains_key(session_id)
            && !self
                .sessions
                .iter()
                .any(|root| root.id.as_str() == session_id))
            || self
                .delegated_tree
                .get(session_id)
                .is_some_and(|node| node.parent_session_ref.is_some())
    }

    /// Delegated child sessions in the ownership tree are coordinated by their
    /// parent session rather than local project/global auto-continue defaults.
    /// A cancelling or cancelled delegated task never auto-continues, and other
    /// delegated children stay opted out unless the user explicitly enabled a
    /// per-session override.
    pub(in crate::app) fn auto_continue_blocked_by_delegation(
        &self,
        session_id: &VibexSessionId,
    ) -> bool {
        let key = session_id.as_str();
        let Some(node) = self.delegated_tree.get(key) else {
            return false;
        };
        if node.parent_session_ref.is_none() {
            return false;
        }
        if matches!(
            node.task_phase,
            Some(
                vibex_core::DelegationTaskPhase::Cancelling
                    | vibex_core::DelegationTaskPhase::Cancelled
            )
        ) {
            return true;
        }
        self.ui_state
            .session
            .auto_continue_session_overrides
            .get(key)
            != Some(&true)
    }

    pub(in crate::app) fn auto_continue_remaining_seconds(
        &self,
        session_id: &VibexSessionId,
    ) -> Option<u8> {
        self.auto_continue_countdowns
            .get(session_id.as_str())
            .map(|countdown| countdown.remaining_seconds)
    }

    pub(in crate::app) fn cancel_auto_continue_countdown(&mut self, session_id: &VibexSessionId) {
        self.auto_continue_countdowns.remove(session_id.as_str());
        self.auto_continue_countdown_tasks
            .remove(session_id.as_str());
    }

    pub(in crate::app) fn cached_auto_continue_turn_status(
        &self,
        session_id: &VibexSessionId,
        session_updated_at_ms: i64,
    ) -> Option<AutoContinueTurnStatus> {
        self.auto_continue_turn_statuses
            .get(session_id.as_str())
            .filter(|status| status.session_updated_at_ms == session_updated_at_ms)
            .copied()
    }

    pub(in crate::app) fn rehydrate_auto_continue_session_ids(&mut self) {
        let unresolved_auto_continue = self
            .auto_continue_session_ids
            .iter()
            .filter(|id| self.registered_session(id).is_none())
            .cloned()
            .collect::<BTreeSet<_>>();
        self.auto_continue_session_ids = self
            .sessions
            .iter()
            .chain(self.delegated_sessions.values())
            .filter(|session| {
                let delegated = self.is_delegated_child_session(session.id.as_str());
                let project_default = self.project_auto_continue_enabled(&session.project_id);
                self.ui_state
                    .session
                    .auto_continue_session_overrides
                    .get(session.id.as_str())
                    .copied()
                    .unwrap_or(!delegated && project_default)
            })
            .map(|session| session.id.as_str().to_string())
            .chain(unresolved_auto_continue)
            .collect();
        // A persisted pause only applies while the auto-continue preference
        // itself is still on.
        self.auto_continue_paused_session_ids
            .retain(|session_id| self.auto_continue_session_ids.contains(session_id));
    }

    pub(in crate::app) fn cache_auto_continue_turn_status(
        &mut self,
        session_id: &VibexSessionId,
        session_updated_at_ms: i64,
        ended_normally: Option<bool>,
        cx: &mut Context<Self>,
    ) -> bool {
        let (explicitly_cancelled, blocked_by_terminal_error) = if self
            .timeline
            .session_id
            .as_ref()
            .is_some_and(|timeline_session_id| {
                timeline_session_id == session_id && !self.timeline.needs_authoritative_refetch
            }) {
            (
                latest_timeline_turn_was_explicitly_cancelled(&self.timeline.items),
                latest_timeline_turn_blocks_auto_continue(&self.timeline.items),
            )
        } else {
            (false, false)
        };
        self.cache_auto_continue_turn_status_detailed(
            session_id,
            session_updated_at_ms,
            ended_normally,
            false,
            explicitly_cancelled,
            blocked_by_terminal_error,
            cx,
        )
    }

    #[cfg(test)]
    pub(in crate::app) fn cache_auto_continue_turn_status_with_cancellation(
        &mut self,
        session_id: &VibexSessionId,
        session_updated_at_ms: i64,
        ended_normally: Option<bool>,
        explicitly_cancelled: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        self.cache_auto_continue_turn_status_detailed(
            session_id,
            session_updated_at_ms,
            ended_normally,
            false,
            explicitly_cancelled,
            false,
            cx,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn cache_auto_continue_turn_status_detailed(
        &mut self,
        session_id: &VibexSessionId,
        session_updated_at_ms: i64,
        ended_normally: Option<bool>,
        confirmed_no_turn: bool,
        explicitly_cancelled: bool,
        blocked_by_terminal_error: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(session) = self.registered_session(session_id.as_str()) else {
            return false;
        };
        if session.updated_at_ms != session_updated_at_ms {
            // The probe answered for a revision that was superseded while it
            // ran. Let a waiting auto-send queue re-evaluate so it can probe the
            // current revision instead of waiting forever.
            self.mark_composer_queue_for_recheck(session_id);
            return false;
        }
        // Only a verdict may displace a verdict, and only a verdict may make
        // the probe still running for this revision redundant. An answer with
        // no verdict has to leave both alone. A load whose turn-window page
        // ends mid-turn is the ordinary source of such an answer, and erasing a
        // probe there canceled the one reader that could still judge the
        // revision after its attempt had been recorded — the sync below then
        // reported an answer as on its way while nothing was coming, so an
        // enabled session restored onto an unfinished turn waited for an event
        // that never arrived. Reselecting the session looked like a fix only
        // because its next load ran before the next probe did.
        let judged_revision = ended_normally.is_some();
        let confirmed_no_turn = !judged_revision && confirmed_no_turn;
        if ended_normally == Some(true) {
            self.auto_continue_failure_states
                .remove(session_id.as_str());
        }
        let keeps_cached_verdict = !judged_revision
            && !confirmed_no_turn
            && self
                .auto_continue_turn_statuses
                .get(session_id.as_str())
                .is_some_and(|status| {
                    status.session_updated_at_ms == session_updated_at_ms
                        && (status.ended_normally.is_some() || status.confirmed_no_turn)
                });
        let changed = if keeps_cached_verdict {
            // The verdict already cached for this revision stands, and the sync
            // below still runs against it.
            false
        } else {
            self.auto_continue_turn_statuses
                .insert(
                    session_id.as_str().to_string(),
                    AutoContinueTurnStatus {
                        session_updated_at_ms,
                        ended_normally,
                        confirmed_no_turn,
                        explicitly_cancelled,
                        blocked_by_terminal_error,
                    },
                )
                .is_none_or(|previous| {
                    previous.session_updated_at_ms != session_updated_at_ms
                        || previous.ended_normally != ended_normally
                        || previous.confirmed_no_turn != confirmed_no_turn
                        || previous.explicitly_cancelled != explicitly_cancelled
                        || previous.blocked_by_terminal_error != blocked_by_terminal_error
                })
        };
        if judged_revision
            && self
                .auto_continue_probe_tasks
                .get(session_id.as_str())
                .is_some_and(|probe| probe.session_updated_at_ms == session_updated_at_ms)
        {
            self.auto_continue_probe_tasks.remove(session_id.as_str());
        }
        self.sync_auto_continue_for_session(session_id, cx);
        // A freshly observed turn outcome can release an auto-send queue that
        // was waiting on an unobserved revision. Re-evaluate on the next frame,
        // where the dispatch path can honor the settled answer.
        self.mark_composer_queue_for_recheck(session_id);
        changed
    }

    /// Flags a waiting auto-send queue for a dispatch re-evaluation on the next
    /// frame. The dispatch path re-reads the completion probe, so a settled
    /// normal completion advances the queue while an abnormal stop keeps
    /// waiting. A queue the user paused is left paused: that state is cleared
    /// only by an explicit resume.
    pub(in crate::app) fn mark_composer_queue_for_recheck(&mut self, session_id: &VibexSessionId) {
        let holds_an_entry = self
            .composer_queue
            .iter()
            .any(|message| message.session_id == *session_id);
        // The queue is one ordered list, so a session that only furnished the
        // turn the queue is waiting on has to wake the same re-evaluation as a
        // session that still holds an entry.
        let holds_the_fence = self
            .composer_queue_dispatch_fences
            .contains_key(session_id.as_str());
        if holds_an_entry || holds_the_fence {
            self.composer_queue_ready_after_continuation_session_ids
                .insert(session_id.as_str().to_string());
        }
    }

    /// Wakes a waiting auto-send for the rows an authoritative overview replaced.
    ///
    /// The list is the whole story for a client that draws the sidebar
    /// projection rather than per-session snapshots, so a settle can reach this
    /// shell only here — another client archived or stopped a turn, or a lagged
    /// fanout swallowed the very snapshot the queue was waiting on. These rows
    /// never pass through [`Self::upsert_session_snapshot`], so a probe answer
    /// pinned to a superseded revision is dropped and the queue is re-armed to
    /// ask the revision the list actually shows.
    pub(in crate::app) fn wake_composer_queue_after_overview(&mut self) {
        let mut referenced = self
            .composer_queue
            .iter()
            .map(|message| message.session_id.clone())
            .collect::<BTreeSet<_>>();
        referenced.extend(
            self.composer_queue_dispatch_fences
                .values()
                .map(|fence| fence.session_id.clone()),
        );
        for session_id in referenced {
            let Some((state, revision)) = self
                .registered_session(session_id.as_str())
                .map(|session| (session.state, session.updated_at_ms))
            else {
                continue;
            };
            let superseded = self
                .auto_continue_turn_statuses
                .get(session_id.as_str())
                .is_some_and(|status| status.session_updated_at_ms != revision);
            if superseded {
                self.auto_continue_turn_statuses.remove(session_id.as_str());
                self.auto_continue_probe_attempts
                    .remove(session_id.as_str());
                self.auto_continue_probe_tasks.remove(session_id.as_str());
                self.cancel_auto_continue_countdown(&session_id);
            }
            // A settled revision nobody has judged yet is what the queue is
            // waiting for; the re-evaluation probes it and a normal completion
            // hands the head over.
            let unjudged = matches!(state, AgentSessionState::Idle | AgentSessionState::Error)
                && self
                    .cached_auto_continue_turn_status(&session_id, revision)
                    .and_then(AutoContinueTurnStatus::composer_queue_verdict)
                    .is_none();
            if superseded || unjudged {
                self.mark_composer_queue_for_recheck(&session_id);
            }
        }
    }

    /// Asks the authority for one session revision's turn outcome.
    ///
    /// Returns whether an answer is on its way: an attempt for this revision is
    /// in flight, or one was started here. An attempt that leaves the revision
    /// unjudged — the read failed, or its window held no verdict — is retried
    /// on the backoff by the attempt itself, because a background session has
    /// no other reader: its live events are dropped when no view shows it, and
    /// nothing else re-reads its timeline. The attempt budget bounds that.
    pub(in crate::app) fn probe_auto_continue_turn_status(
        &mut self,
        session_id: VibexSessionId,
        session_updated_at_ms: i64,
        cx: &mut Context<Self>,
    ) -> bool {
        if self
            .auto_continue_probe_tasks
            .get(session_id.as_str())
            .is_some_and(|probe| probe.session_updated_at_ms == session_updated_at_ms)
        {
            return true;
        }
        // One probe per revision per backoff window, and a bounded number of
        // them. A probe whose answer cannot be cached (the session moved on
        // while it ran) would otherwise be re-issued by the next sync, which is
        // how a single idle session kept a repaint loop alive.
        if let Some(attempt) = self
            .auto_continue_probe_attempts
            .get(session_id.as_str())
            .filter(|attempt| attempt.session_updated_at_ms == session_updated_at_ms)
        {
            if attempt.attempts >= AUTO_CONTINUE_PROBE_MAX_ATTEMPTS {
                return false;
            }
            if attempt.attempted_at.elapsed() < AUTO_CONTINUE_PROBE_RETRY_BACKOFF {
                return true;
            }
        }
        self.start_auto_continue_probe(session_id, session_updated_at_ms, cx)
    }

    /// Issues one completion probe and schedules what follows from its answer.
    ///
    /// The ungated half of [`Self::probe_auto_continue_turn_status`]: the
    /// retry of an answer that could not judge its revision has already waited
    /// the backoff, so only the attempt budget decides there.
    pub(in crate::app) fn start_auto_continue_probe(
        &mut self,
        session_id: VibexSessionId,
        session_updated_at_ms: i64,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(backend) = self.backend.clone() else {
            return false;
        };
        self.record_auto_continue_probe_attempt(&session_id, session_updated_at_ms);
        let probe_key = session_id.as_str().to_string();
        let probe_session_id = session_id.clone();
        let task_probe_key = probe_key.clone();
        let probe_permits = self.remote_reads.probe_permits.clone();
        let task = cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let request_session_id = probe_session_id.clone();
                let runner = gpui_tokio::Tokio::spawn(cx, async move {
                    // Every enabled idle session is probed on connect and after
                    // each settle, so the probes share a small pool instead of
                    // each taking a slot of the authority's RPC budget. A probe
                    // dropped while it waits gives its turn up with it.
                    let _permit = probe_permits.acquire_owned().await;
                    // The verdict reads only the newest turn: its last
                    // conversational item and whether its retry budget ran out.
                    // One budgeted turn answers that without moving the
                    // session's history.
                    backend
                        .agent()
                        .fetch_timeline(FetchTimelineRequest {
                            session_id: request_session_id,
                            after_sequence: None,
                            before_sequence: None,
                            limit: AUTO_CONTINUE_PROBE_PAGE_LIMIT,
                            max_turns: Some(1),
                            max_bytes: Some(AUTO_CONTINUE_PROBE_MAX_BYTES),
                        })
                        .await
                });
                let outcome = runner.await;
                let retry = entity
                    .update(cx, |this, cx| {
                        let probe_is_current = this
                            .auto_continue_probe_tasks
                            .get(&task_probe_key)
                            .is_some_and(|probe| {
                                probe.session_updated_at_ms == session_updated_at_ms
                            });
                        if !probe_is_current {
                            // The session moved on while this probe ran, so its
                            // answer cannot settle the current revision. Re-arm
                            // a waiting queue so the next frame probes the
                            // revision that is actually current instead of
                            // stranding it.
                            this.mark_composer_queue_for_recheck(&probe_session_id);
                            return false;
                        }
                        this.auto_continue_probe_tasks.remove(&task_probe_key);

                        let (
                            ended_normally,
                            confirmed_no_turn,
                            explicitly_cancelled,
                            blocked_by_terminal_error,
                        ) = match outcome {
                            Ok(Ok(page)) if page.session_id == probe_session_id => {
                                let ended = latest_timeline_turn_ended_normally(&page.items);
                                let confirmed_empty = ended.is_none() && !page.has_older;
                                (
                                    ended,
                                    confirmed_empty,
                                    latest_timeline_turn_was_explicitly_cancelled(&page.items),
                                    latest_timeline_turn_blocks_auto_continue(&page.items),
                                )
                            }
                            _ => this
                                .timeline
                                .session_id
                                .as_ref()
                                .filter(|timeline_session_id| {
                                    *timeline_session_id == &probe_session_id
                                        && !this.timeline.needs_authoritative_refetch
                                })
                                .map(|_| {
                                    let ended =
                                        latest_timeline_turn_ended_normally(&this.timeline.items);
                                    let confirmed_empty =
                                        ended.is_none() && !this.timeline_has_older;
                                    (
                                        ended,
                                        confirmed_empty,
                                        latest_timeline_turn_was_explicitly_cancelled(
                                            &this.timeline.items,
                                        ),
                                        latest_timeline_turn_blocks_auto_continue(
                                            &this.timeline.items,
                                        ),
                                    )
                                })
                                .unwrap_or((None, false, false, false)),
                        };
                        let changed = this.cache_auto_continue_turn_status_detailed(
                            &probe_session_id,
                            session_updated_at_ms,
                            ended_normally,
                            confirmed_no_turn,
                            explicitly_cancelled,
                            blocked_by_terminal_error,
                            cx,
                        );
                        this.schedule_composer_queue_flush(cx);
                        if changed {
                            cx.notify();
                        }
                        // An answer that leaves the revision unjudged is asked
                        // again: a background session's only reader is this
                        // probe, and its read can race the turn's own write.
                        // The attempt budget bounds the asking.
                        ended_normally.is_none()
                            && (this.auto_continue_probe_retry_allowed(&probe_session_id)
                                || (!confirmed_no_turn
                                    && this.composer_queue_probe_retry_allowed(&probe_session_id)))
                    })
                    .unwrap_or(false);
                if !retry {
                    return;
                }
                // The wait cannot live in this task: the task's own handle was
                // dropped with the probe entry above, and dropping a task
                // cancels it. A detached retry re-reads the session's state and
                // its attempt budget before it asks anything, so a session that
                // moved on while the backoff ran costs one no-op.
                let retry_session_id = probe_session_id.clone();
                let retry_entity = entity.clone();
                cx.spawn(async move |cx: &mut gpui::AsyncApp| {
                    cx.background_executor()
                        .timer(AUTO_CONTINUE_PROBE_RETRY_BACKOFF)
                        .await;
                    let _ = retry_entity.update(cx, |this, cx| {
                        this.retry_auto_continue_probe(&retry_session_id, cx);
                    });
                })
                .detach();
            },
        );
        self.auto_continue_probe_tasks.insert(
            probe_key,
            AutoContinueProbeTask {
                session_updated_at_ms,
                _task: task,
            },
        );
        true
    }

    /// Re-asks for a session's turn outcome after an attempt could not judge
    /// the revision it ran for.
    ///
    /// The revision is read here rather than carried over, and a probe already
    /// in flight for the session owns the answer: a session that moved on while
    /// the attempt ran is judged by the probe its own update started, not by a
    /// stale one this retry would issue.
    pub(in crate::app) fn retry_auto_continue_probe(
        &mut self,
        session_id: &VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        if self
            .auto_continue_probe_tasks
            .contains_key(session_id.as_str())
        {
            return;
        }
        let Some(session_updated_at_ms) = self
            .registered_session(session_id.as_str())
            .map(|session| session.updated_at_ms)
        else {
            return;
        };
        // An answer that arrived while this retry waited already judges the
        // revision that is current now, so there is nothing to ask.
        if self
            .cached_auto_continue_turn_status(session_id, session_updated_at_ms)
            .and_then(|status| status.ended_normally)
            .is_some()
        {
            return;
        }
        let retry_for_queue = !self
            .cached_auto_continue_turn_status(session_id, session_updated_at_ms)
            .is_some_and(|status| status.confirmed_no_turn)
            && self.composer_queue_probe_retry_allowed(session_id);
        if !self.auto_continue_probe_retry_allowed(session_id) && !retry_for_queue {
            return;
        }
        self.start_auto_continue_probe(session_id.clone(), session_updated_at_ms, cx);
    }

    /// Whether a queued message waiting on an unjudged settled turn may retry
    /// its completion probe within the per-revision attempt budget.
    pub(in crate::app) fn composer_queue_probe_retry_allowed(
        &self,
        session_id: &VibexSessionId,
    ) -> bool {
        self.composer_queue
            .iter()
            .any(|message| message.session_id == *session_id)
            && self
                .registered_session(session_id.as_str())
                .is_some_and(|session| {
                    matches!(
                        session.state,
                        AgentSessionState::Idle | AgentSessionState::Error
                    )
                })
            && self
                .auto_continue_probe_attempts
                .get(session_id.as_str())
                .is_none_or(|attempt| attempt.attempts < AUTO_CONTINUE_PROBE_MAX_ATTEMPTS)
    }

    /// Whether an attempt that could not judge its revision is worth repeating.
    ///
    /// The retry asks for the revision that is current when it fires, so a
    /// session that moved on is left to the sync that observed the newer
    /// revision rather than being probed for a revision that no longer exists.
    pub(in crate::app) fn auto_continue_probe_retry_allowed(
        &self,
        session_id: &VibexSessionId,
    ) -> bool {
        self.auto_continue_enabled(session_id)
            && !self.auto_continue_blocked_by_delegation(session_id)
            && self
                .registered_session(session_id.as_str())
                .is_some_and(|session| {
                    matches!(
                        session.state,
                        AgentSessionState::Idle | AgentSessionState::Error
                    )
                })
            && self
                .auto_continue_probe_attempts
                .get(session_id.as_str())
                .is_none_or(|attempt| attempt.attempts < AUTO_CONTINUE_PROBE_MAX_ATTEMPTS)
    }

    /// Records one completion-probe attempt. The count is per revision, so a
    /// session that moves on starts a fresh budget instead of inheriting the
    /// attempts its previous revision spent.
    pub(in crate::app) fn record_auto_continue_probe_attempt(
        &mut self,
        session_id: &VibexSessionId,
        session_updated_at_ms: i64,
    ) {
        let attempts = self
            .auto_continue_probe_attempts
            .get(session_id.as_str())
            .filter(|attempt| attempt.session_updated_at_ms == session_updated_at_ms)
            .map_or(0, |attempt| attempt.attempts);
        self.auto_continue_probe_attempts.insert(
            session_id.as_str().to_string(),
            AutoContinueProbeAttempt {
                session_updated_at_ms,
                attempted_at: Instant::now(),
                attempts: attempts.saturating_add(1),
            },
        );
    }

    /// The reader's own switch on one row: it writes a session override, which
    /// is what keeps this row where the reader put it under any default.
    pub(in crate::app) fn set_auto_continue_enabled(
        &mut self,
        session_id: VibexSessionId,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        self.apply_auto_continue_enabled(&session_id, enabled, cx);
        self.ui_state
            .session
            .auto_continue_session_overrides
            .insert(session_id.as_str().to_string(), enabled);
        self.ui_state
            .session
            .auto_continue_paused_session_ids
            .clone_from(&self.auto_continue_paused_session_ids);
        self.ui_state
            .session
            .auto_continue_stopped_session_ids
            .clone_from(&self.auto_continue_stopped_session_ids);
        self.queue_ui_state();
        self.publish_sidebar_invalidation();
        cx.notify();
    }

    /// Switches one session's effective state without writing an override.
    ///
    /// The callers that resolve a default use this: persisting a row as if the
    /// reader had clicked it would turn the default into thousands of
    /// overrides and make the switch impossible to turn back off.
    pub(in crate::app) fn apply_auto_continue_enabled(
        &mut self,
        session_id: &VibexSessionId,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        if enabled {
            let newly_enabled = self
                .auto_continue_session_ids
                .insert(session_id.as_str().to_string());
            self.auto_continue_paused_turn_session_ids
                .remove(session_id.as_str());
            self.lift_auto_continue_stop(session_id.as_str());
            self.auto_continue_handled_turns.remove(session_id.as_str());
            self.auto_continue_failure_states
                .remove(session_id.as_str());
            self.auto_continue_paused_session_ids
                .remove(session_id.as_str());
            if newly_enabled {
                self.sync_auto_continue_for_session(session_id, cx);
            }
        } else {
            self.auto_continue_session_ids.remove(session_id.as_str());
            self.auto_continue_paused_turn_session_ids
                .remove(session_id.as_str());
            self.lift_auto_continue_stop(session_id.as_str());
            self.auto_continue_handled_turns.remove(session_id.as_str());
            self.auto_continue_failure_states
                .remove(session_id.as_str());
            self.auto_continue_paused_session_ids
                .remove(session_id.as_str());
            self.auto_continue_probe_tasks.remove(session_id.as_str());
            self.auto_continue_probe_attempts
                .remove(session_id.as_str());
            self.cancel_auto_continue_countdown(session_id);
        }
    }

    /// Applies one auto-continue setting to every session of a menu selection.
    ///
    /// A batch reads as one switch: the menu shows it checked only when every
    /// row has auto-continue on, and flipping it sets them all to the same
    /// state instead of toggling each row against the others.
    pub(in crate::app) fn set_auto_continue_enabled_for_sessions(
        &mut self,
        session_ids: &[String],
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        for session_id in session_ids {
            if let Ok(session_id) = VibexSessionId::parse(session_id.clone()) {
                self.set_auto_continue_enabled(session_id, enabled, cx);
            }
        }
    }

    pub(in crate::app) fn sync_auto_continue_for_session(
        &mut self,
        session_id: &VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        let Some((session_state, session_updated_at_ms)) = self
            .registered_session(session_id.as_str())
            .map(|session| (session.state, session.updated_at_ms))
        else {
            self.cancel_auto_continue_countdown(session_id);
            return;
        };
        let cached_status =
            self.cached_auto_continue_turn_status(session_id, session_updated_at_ms);
        // Only a verdict settles a revision. An answer the authority could not
        // give — a failed read, or a window with no conversational turn — keeps
        // the revision unjudged, so the probe is asked again (on its backoff)
        // instead of the revision latching as "needs no continuation" until the
        // reader happens to reselect the session. Once this revision's probe
        // budget is spent, the evaluation below runs with what it has: an
        // `Error` session continues, an `Idle` one, which has no turn to
        // continue, does not.
        let settled_status = cached_status.and_then(|status| status.ended_normally);
        let steering_dispatch_pending = self
            .composer_queue_steering_dispatches
            .contains_key(session_id.as_str());
        let blocked_by_delegation = self.auto_continue_blocked_by_delegation(session_id);
        let explicitly_cancelled = cached_status.is_some_and(|status| status.explicitly_cancelled);
        let blocked_by_terminal_error =
            cached_status.is_some_and(|status| status.blocked_by_terminal_error);
        let circuit_broken = self
            .auto_continue_failure_states
            .get(session_id.as_str())
            .is_some_and(|state| state.circuit_broken);
        if self.auto_continue_enabled(session_id)
            && !blocked_by_delegation
            && !circuit_broken
            && matches!(
                session_state,
                AgentSessionState::Idle | AgentSessionState::Error
            )
            && settled_status.is_none()
            && !self.session_turn_pending(session_id)
            && !steering_dispatch_pending
            && self.probe_auto_continue_turn_status(session_id.clone(), session_updated_at_ms, cx)
        {
            self.cancel_auto_continue_countdown(session_id);
            return;
        }
        if !matches!(
            session_state,
            AgentSessionState::Idle | AgentSessionState::Error
        ) {
            // The turn is live, so the revision a continuation was already sent
            // for is done with. A stop's pause is not: it has to outlive the
            // running revision it was set on and suppress the continuation of
            // the revision the turn settles into.
            self.auto_continue_handled_turns.remove(session_id.as_str());
        }
        let should_start = !steering_dispatch_pending
            && !blocked_by_delegation
            && !explicitly_cancelled
            && !blocked_by_terminal_error
            && !circuit_broken
            && auto_continue_should_start(
                self.auto_continue_enabled(session_id),
                session_state,
                settled_status,
                self.session_turn_pending(session_id),
                self.auto_continue_paused_turn_session_ids
                    .contains(session_id.as_str()),
                self.auto_continue_handled_turns
                    .get(session_id.as_str())
                    .copied(),
                session_updated_at_ms,
                self.auto_continue_paused_session_ids
                    .contains(session_id.as_str()),
            );
        if !should_start {
            self.cancel_auto_continue_countdown(session_id);
            return;
        }
        if self
            .auto_continue_countdowns
            .get(session_id.as_str())
            .is_some_and(|countdown| countdown.session_updated_at_ms == session_updated_at_ms)
        {
            return;
        }
        self.start_auto_continue_countdown(session_id.clone(), session_updated_at_ms, cx);
    }

    /// Drops expired switch notices, repainting only when one actually leaves.
    ///
    /// It runs on its own timer rather than from the event handler, because
    /// `apply_desktop_event` must not repaint: a burst of background gateway
    /// events would then repaint every pane. This is the one path that does
    /// paint, and only when the screen really changes.
    pub(in crate::app) fn retire_failover_notices(&mut self, cx: &mut Context<Self>) {
        cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                loop {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(500))
                        .await;
                    let keep_going = entity
                        .update(cx, |this, cx| {
                            let now = vibex_core::unix_timestamp_ms();
                            let before = this.failover_notices.len();
                            this.failover_notices
                                .retain(|notice| notice.expires_at_ms > now);
                            if this.failover_notices.len() != before {
                                cx.notify();
                            }
                            !this.failover_notices.is_empty()
                        })
                        .unwrap_or(false);
                    if !keep_going {
                        break;
                    }
                }
            },
        )
        .detach();
    }

    /// Shows a failover prompt and starts its countdown.
    ///
    /// The prompt is accepted by default: an unanswered one switches, and this
    /// surface must not contradict that. So the countdown expiring sends nothing
    /// — the gateway's own deadline has already settled the request, and a late
    /// answer would be refused. Only a click sends an answer.
    pub(in crate::app) fn show_failover_prompt(
        &mut self,
        prompt: vibex_core::GatewayFailoverPrompt,
        cx: &mut Context<Self>,
    ) {
        let remaining_ms = prompt.remaining_ms(vibex_core::unix_timestamp_ms());
        let remaining_seconds = u8::try_from((remaining_ms + 999) / 1000).unwrap_or(0);
        let prompt_id = prompt.id.clone();
        self.failover_countdown = Some(FailoverCountdown {
            prompt,
            remaining_seconds,
        });
        let task = cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                loop {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(250))
                        .await;
                    let keep_ticking = entity
                        .update(cx, |this, cx| this.tick_failover_countdown(&prompt_id, cx))
                        .unwrap_or(false);
                    if !keep_ticking {
                        break;
                    }
                }
            },
        );
        self.failover_countdown_task = Some(task);
        cx.notify();
    }

    /// Recomputes the shown remainder; returns whether to keep ticking.
    pub(in crate::app) fn tick_failover_countdown(
        &mut self,
        prompt_id: &vibex_core::RequestId,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(countdown) = self.failover_countdown.as_mut() else {
            return false;
        };
        if &countdown.prompt.id != prompt_id {
            return false;
        }
        let remaining_ms = countdown
            .prompt
            .remaining_ms(vibex_core::unix_timestamp_ms());
        if remaining_ms <= 0 {
            // The gateway has already taken the default; drop the prompt rather
            // than leave a dead one on screen for the next repaint to draw.
            self.failover_countdown = None;
            self.failover_countdown_task = None;
            cx.notify();
            return false;
        }
        let remaining_seconds = u8::try_from((remaining_ms + 999) / 1000).unwrap_or(0);
        if countdown.remaining_seconds != remaining_seconds {
            countdown.remaining_seconds = remaining_seconds;
            cx.notify();
        }
        true
    }

    /// Sends the user's answer and clears the prompt.
    pub(in crate::app) fn answer_failover(
        &mut self,
        answer: vibex_core::GatewayFailoverAnswer,
        cx: &mut Context<Self>,
    ) {
        let Some(countdown) = self.failover_countdown.take() else {
            return;
        };
        self.failover_countdown_task = None;
        let prompt_id = countdown.prompt.id.clone();
        let Some(backend) = self.backend.clone() else {
            return;
        };
        // Detached: the answer is fire-and-forget, and the prompt is already off
        // screen, so there is nothing left for a handle to cancel. It still
        // runs on the Tokio runtime: the write touches SQLite, and polling it
        // from the foreground executor would stall the frame.
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .management()
                .answer_model_gateway_failover(prompt_id, answer)
                .await
        });
        cx.spawn(
            async move |_entity: WeakEntity<Self>, _cx: &mut gpui::AsyncApp| {
                let result = runner.await.unwrap_or_else(|_| {
                    Err(vibex_backend::BackendError::failed(
                        "gateway_failover_answer_cancelled",
                        "the runtime stopped before the failover answer was delivered",
                    ))
                });
                // `Ok(false)` means the window closed first, which is a settled
                // prompt and not something to report.
                if let Err(error) = result {
                    tracing::warn!(%error, "failed to answer a model gateway failover prompt");
                }
            },
        )
        .detach();
        cx.notify();
    }

    pub(in crate::app) fn start_auto_continue_countdown(
        &mut self,
        session_id: VibexSessionId,
        session_updated_at_ms: i64,
        cx: &mut Context<Self>,
    ) {
        self.cancel_auto_continue_countdown(&session_id);
        let session_key = session_id.as_str().to_string();
        let remaining_seconds = self
            .auto_continue_failure_states
            .get(&session_key)
            .map(AutoContinueFailureState::next_countdown_seconds)
            .unwrap_or(AUTO_CONTINUE_COUNTDOWN_SECONDS);
        self.auto_continue_countdowns.insert(
            session_key.clone(),
            AutoContinueCountdown {
                session_id: session_id.clone(),
                session_updated_at_ms,
                remaining_seconds,
            },
        );
        let timer_session_id = session_id.clone();
        let task = cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                loop {
                    cx.background_executor()
                        .timer(AUTO_CONTINUE_TICK_INTERVAL)
                        .await;
                    let keep_ticking = entity
                        .update(cx, |this, cx| {
                            this.tick_auto_continue_countdown(&timer_session_id, cx)
                        })
                        .unwrap_or(false);
                    if !keep_ticking {
                        break;
                    }
                }
            },
        );
        self.auto_continue_countdown_tasks.insert(session_key, task);
    }

    pub(in crate::app) fn tick_auto_continue_countdown(
        &mut self,
        session_id: &VibexSessionId,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(countdown) = self
            .auto_continue_countdowns
            .get(session_id.as_str())
            .cloned()
        else {
            self.auto_continue_countdown_tasks
                .remove(session_id.as_str());
            return false;
        };
        let current_session = self.registered_session(countdown.session_id.as_str());
        let countdown_is_current = current_session.is_some_and(|session| {
            let cached_status =
                self.cached_auto_continue_turn_status(session_id, session.updated_at_ms);
            let circuit_broken = self
                .auto_continue_failure_states
                .get(session_id.as_str())
                .is_some_and(|state| state.circuit_broken);
            !self.auto_continue_blocked_by_delegation(session_id)
                && !circuit_broken
                && !cached_status.is_some_and(|status| {
                    status.explicitly_cancelled || status.blocked_by_terminal_error
                })
                && auto_continue_should_start(
                    self.auto_continue_enabled(session_id),
                    session.state,
                    cached_status.and_then(|status| status.ended_normally),
                    self.session_turn_pending(session_id),
                    self.auto_continue_paused_turn_session_ids
                        .contains(session_id.as_str()),
                    self.auto_continue_handled_turns
                        .get(session_id.as_str())
                        .copied(),
                    session.updated_at_ms,
                    self.auto_continue_paused_session_ids
                        .contains(session_id.as_str()),
                )
                && cached_status.is_some()
                && session.updated_at_ms == countdown.session_updated_at_ms
        });
        if !countdown_is_current {
            self.cancel_auto_continue_countdown(session_id);
            cx.notify();
            return false;
        }
        if countdown.remaining_seconds > 1 {
            if let Some(countdown) = self.auto_continue_countdowns.get_mut(session_id.as_str()) {
                countdown.remaining_seconds -= 1;
            }
            cx.notify();
            return true;
        }
        if self.agent_action_pending {
            return true;
        }

        self.auto_continue_countdowns.remove(session_id.as_str());
        self.auto_continue_countdown_tasks
            .remove(session_id.as_str());
        self.auto_continue_handled_turns.insert(
            session_id.as_str().to_string(),
            countdown.session_updated_at_ms,
        );
        self.continue_session_by_id(
            session_id.clone(),
            Some(countdown.session_updated_at_ms),
            cx,
        );
        false
    }

    /// Holds back the continuation that would follow the turn the reader
    /// stopped, without suspending the session's own auto-continue preference.
    ///
    /// A stop speaks about the turn in front of the reader: the continuation
    /// that was about to follow it must not fire, but the session stays armed
    /// for the turns after it. The persisted suspension — the pause badge and
    /// the "Resume auto continue" entry — belongs to the reader's explicit
    /// pause of the countdown, and switching auto-continue off belongs to the
    /// switch. Neither is a side effect of stopping a turn.
    ///
    /// The decision outlives the process even though it is only about one turn:
    /// the reader stopped the turn they were reading, and a relaunch that
    /// forgot that re-judged it as unfinished and continued it seconds later.
    /// It travels in its own set, so the badge and the resume entry stay the
    /// pause button's alone.
    pub(in crate::app) fn pause_next_auto_continue(
        &mut self,
        session_id: &VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        if let Some(countdown) = self.auto_continue_countdowns.remove(session_id.as_str()) {
            self.auto_continue_handled_turns.insert(
                session_id.as_str().to_string(),
                countdown.session_updated_at_ms,
            );
        }
        self.auto_continue_countdown_tasks
            .remove(session_id.as_str());
        if self.auto_continue_enabled(session_id) {
            self.auto_continue_paused_turn_session_ids
                .insert(session_id.as_str().to_string());
            if self
                .auto_continue_stopped_session_ids
                .insert(session_id.as_str().to_string())
            {
                self.mirror_auto_continue_stopped_session_ids(cx);
            }
        }
    }

    /// Drops a stop because the turn it held back is over.
    ///
    /// The removal has to reach the file as well: a stop left there is restored
    /// as a pause by the next launch, which is the very resurrection the
    /// persisted set exists to avoid. It reports whether the set changed, so a
    /// caller can keep the write to once per stop rather than once per snapshot.
    pub(in crate::app) fn lift_auto_continue_stop(&mut self, session_id: &str) -> bool {
        if !self.auto_continue_stopped_session_ids.remove(session_id) {
            return false;
        }
        self.ui_state
            .session
            .auto_continue_stopped_session_ids
            .clone_from(&self.auto_continue_stopped_session_ids);
        self.queue_ui_state();
        self.publish_sidebar_invalidation();
        true
    }

    /// Writes the stop's hold into the persisted state it is restored from.
    ///
    /// Deliberately narrow: only the stop set moves, so a stop never rewrites
    /// the reader's pause set or their auto-continue preferences.
    pub(in crate::app) fn mirror_auto_continue_stopped_session_ids(
        &mut self,
        cx: &mut Context<Self>,
    ) {
        self.ui_state
            .session
            .auto_continue_stopped_session_ids
            .clone_from(&self.auto_continue_stopped_session_ids);
        self.queue_ui_state();
        self.publish_sidebar_invalidation();
        cx.notify();
    }

    pub(in crate::app) fn pause_auto_continue(
        &mut self,
        session_id: &VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        // A manual pause suspends this session's auto-continue without
        // discarding its persisted preference: the pause survives restarts and
        // clears only when the user resumes it or sends a new message.
        if self.auto_continue_enabled(session_id)
            && self
                .auto_continue_paused_session_ids
                .insert(session_id.as_str().to_string())
        {
            self.ui_state
                .session
                .auto_continue_paused_session_ids
                .clone_from(&self.auto_continue_paused_session_ids);
            self.queue_ui_state();
            self.invalidate_sidebar_projection_cache();
            self.publish_sidebar_invalidation();
        }
        if let Some(countdown) = self.auto_continue_countdowns.remove(session_id.as_str()) {
            self.auto_continue_paused_turn_session_ids
                .insert(session_id.as_str().to_string());
            self.auto_continue_handled_turns.insert(
                session_id.as_str().to_string(),
                countdown.session_updated_at_ms,
            );
        }
        self.auto_continue_countdown_tasks
            .remove(session_id.as_str());
        cx.notify();
    }

    /// Lifts the persisted auto-continue suspension the user installed by
    /// pausing the countdown, together with the turn-scoped pause a stop may
    /// have left behind.
    pub(in crate::app) fn resume_auto_continue(
        &mut self,
        session_id: &VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        if !self
            .auto_continue_paused_session_ids
            .remove(session_id.as_str())
        {
            return;
        }
        self.ui_state
            .session
            .auto_continue_paused_session_ids
            .clone_from(&self.auto_continue_paused_session_ids);
        self.auto_continue_paused_turn_session_ids
            .remove(session_id.as_str());
        // Resuming is the reader asking for the continuation a stop held back,
        // so the durably recorded hold goes with the in-memory one.
        self.lift_auto_continue_stop(session_id.as_str());
        self.auto_continue_handled_turns.remove(session_id.as_str());
        self.auto_continue_failure_states
            .remove(session_id.as_str());
        self.queue_ui_state();
        self.invalidate_sidebar_projection_cache();
        self.publish_sidebar_invalidation();
        self.sync_auto_continue_for_session(session_id, cx);
        cx.notify();
    }

    /// Lifts the persisted suspension for every paused session of a selection.
    pub(in crate::app) fn resume_auto_continue_for_sessions(
        &mut self,
        session_ids: &[String],
        cx: &mut Context<Self>,
    ) {
        for session_id in session_ids {
            if let Ok(session_id) = VibexSessionId::parse(session_id.clone()) {
                self.resume_auto_continue(&session_id, cx);
            }
        }
    }

    pub(in crate::app) fn activate_continue_button(&mut self, cx: &mut Context<Self>) {
        let Some(session_id) = self.selected_session_id.clone() else {
            return;
        };
        if self
            .auto_continue_countdowns
            .contains_key(session_id.as_str())
        {
            self.pause_auto_continue(&session_id, cx);
        } else {
            self.continue_session(cx);
        }
    }

    pub(in crate::app) fn invalidate_sidebar_projection_cache(&mut self) {
        let runtime_id = self.active_sidebar_runtime_id();
        self.sidebar_store.invalidate_projection(&runtime_id);
    }

    /// Parks the sidebar arrangement of the runtime authority the workbench is
    /// leaving and restores the arrangement remembered for `authority`.
    ///
    /// Sidebar order and folder ids only mean something inside the runtime that
    /// produced them.  Without this switch, connecting to a paired server would
    /// reconcile — and then persist — the embedded runtime's arrangement
    /// against the server's project list, deleting the user's project order and
    /// folders.
    pub(in crate::app) fn activate_sidebar_authority(
        &mut self,
        authority: &str,
        cx: &mut Context<Self>,
    ) {
        if self.ui_state.sidebar.active_authority() == authority {
            self.ui_state.bot_sidebar.switch_authority(authority);
            self.ui_state.composer.switch_authority(authority);
            self.restore_parked_optimistic_submissions(authority);
            self.restore_parked_unread_state(authority);
            return;
        }
        let previous_authority = self.ui_state.sidebar.active_authority().to_string();
        // Flush the live selection state into the arrangement being parked.
        self.queue_agent_ui_state();
        self.park_active_composer_queue(&previous_authority);
        self.park_active_optimistic_submissions(&previous_authority);
        self.park_active_unread_state(&previous_authority);
        self.ui_state.sidebar.switch_authority(authority);
        self.ui_state.bot_sidebar.switch_authority(authority);
        self.ui_state.composer.switch_authority(authority);
        let route_group_order = self.ui_state.composer.route_group_order.clone();
        self.management_view.update(cx, |management, cx| {
            management.set_route_group_order(route_group_order, cx);
        });
        self.restore_parked_composer_queue(authority);
        self.restore_parked_optimistic_submissions(authority);
        self.restore_parked_unread_state(authority);
        self.delegated_collapsed_ids = self
            .ui_state
            .sidebar
            .collapsed_delegated_session_ids
            .clone();
        self.delegated_sessions.clear();
        self.delegated_tree.clear();
        self.delegated_pages.clear();
        self.session_group_view_loads.clear();
        self.session_group_view_errors.clear();
        self.delegated_tree_generation = self.delegated_tree_generation.wrapping_add(1);
        self.composer_delegations.clear();
        self.delegated_refresh_task = None;
        self.delegated_refresh_offset = 0;
        self.delegated_roots_dirty = false;
        self.composer_queue_session_loads.clear();
        self.delegated_reveal_target = None;
        self.delegated_deferred_parent = None;
        self.sidebar_visible_session_ids.clear();
        self.delegated_row_focus.borrow_mut().clear();
        self.sidebar_state.row_order = self.ui_state.sidebar.session_order.clone();
        self.sidebar_state.pinned_ids = self.ui_state.sidebar.pinned_session_ids.clone();
        self.sidebar_state.collapsed_ids = self.ui_state.sidebar.collapsed_project_ids.clone();
        self.sidebar_state.clear_selection();
        self.sidebar_move_selected_items.clear();
        self.sidebar_move_selection_anchor = None;
        self.legacy_folder_reconcile_inputs = None;
        self.invalidate_sidebar_projection_cache();
        self.queue_agent_ui_state();
        cx.notify();
    }

    /// Resolves the User/Bot control classification for one sidebar session on
    /// `runtime_id`.
    ///
    /// Live `bot_shell` state is authoritative once the active focal runtime has
    /// loaded its sessions and Bot snapshot; non-focal runtimes — and a focal
    /// runtime whose sessions or Bot snapshot are still loading after a switch —
    /// fall back to that runtime's mirrored Bot custody metadata in
    /// [`Self::sidebar_mirrors`].
    pub(in crate::app) fn sidebar_session_control_kind_for_runtime(
        &self,
        runtime_id: &str,
        session_id: &VibexSessionId,
    ) -> SidebarSessionControlKind {
        let is_active_runtime = runtime_id == self.active_sidebar_runtime_id();
        if is_active_runtime
            && self.sessions_loaded
            && !self.bot_shell.is_awaiting_backend_snapshot()
        {
            return self.bot_shell.session_control_kind(session_id);
        }
        if let Some(mirror) = self.sidebar_mirrors.get(runtime_id) {
            let (bot_created, bot_controlled) = mirror.bot_session_control_flags(session_id);
            return SidebarSessionControlKind::from_bot_flags(bot_created, bot_controlled);
        }
        if is_active_runtime {
            return self.bot_shell.session_control_kind(session_id);
        }
        SidebarSessionControlKind::user_only()
    }

    /// The sidebar projection with the toolbar's session filter applied.
    ///
    /// The filter is a presentation decision, so it is applied to the rows in
    /// front of the projection rather than compiled into it: every action the
    /// sidebar builds (drag, batch, menus) reads the same filtered list, and the
    /// placement tree never learns about it. A project with no row left after
    /// the filter leaves the column entirely, because a card that opens onto
    /// nothing is a row the reader cannot use.
    ///
    /// The cache holds the unfiltered projection, so switching the filter is a
    /// walk over the sessions rather than a rebuild of the workspaces, the
    /// agent summaries and the organization tree.
    pub(in crate::app) fn sidebar_filtered_groups(&mut self) -> Rc<Vec<SidebarProjectProjection>> {
        let runtime_id = self.active_sidebar_runtime_id();
        if !self.sessions_loaded && self.sidebar_mirrors.get(&runtime_id).is_some() {
            return self.sidebar_filtered_groups_for_runtime(&runtime_id);
        }
        let mut groups = self.sidebar_workspace_groups("");
        if !self.bot_shell.bot_owned_workspace_ids.is_empty() {
            let pruned = groups
                .iter()
                .filter_map(|group| {
                    let workspaces = group
                        .workspaces
                        .iter()
                        .filter(|ws| !self.should_hide_sidebar_workspace(&ws.workspace.id))
                        .cloned()
                        .collect::<Vec<_>>();
                    let compact_sessions = group
                        .compact_sessions
                        .iter()
                        .filter(|s| !self.should_hide_sidebar_workspace(&s.workspace_id))
                        .cloned()
                        .collect::<Vec<_>>();
                    (!workspaces.is_empty() || !compact_sessions.is_empty()).then(|| {
                        SidebarProjectProjection {
                            row_id: group.row_id.clone(),
                            project: group.project.clone(),
                            workspaces,
                            compact_sessions,
                        }
                    })
                })
                .collect::<Vec<_>>();
            groups = Rc::new(pruned);
        }
        let filter = self.sidebar_session_filter;
        if !filter.narrowed() {
            return groups;
        }
        let unread = &self.unread_agent_completion_session_ids;
        let pinned = &self.sidebar_state.pinned_ids;
        let pending_user_request_ids = &self.pending_user_request_ids;
        let turn_pending = &self.pending_agent_turn_session_ids;
        let today = chrono::Local::now().date_naive();
        let filtered = groups
            .iter()
            .filter_map(|group| {
                let keep = |session: &AgentSession| {
                    // The filter and the row must agree about a terminal
                    // session, so both take the shared projection: filtering by
                    // the lifecycle state put a working terminal Agent in the
                    // "all" bucket and out of the "running" one.
                    let state = sidebar_session_display_state(
                        session.display_state(),
                        turn_pending.contains(session.id.as_str()),
                    );
                    let state = if session_awaits_user_input(
                        session.display_state(),
                        pending_user_request_ids,
                        session.id.as_str(),
                    ) {
                        AgentSessionState::NeedsInput
                    } else {
                        state
                    };
                    sidebar_session_matches_filter_on_date(
                        session,
                        filter,
                        state,
                        unread,
                        pinned,
                        self.sidebar_session_control_kind_for_runtime(&runtime_id, &session.id),
                        today,
                    )
                };
                // A worktree whose band the filter emptied leaves the column
                // with it: an empty card would claim that Worktree has no
                // sessions, which is a statement about the repository rather
                // than about the filter. Recompute `agent_summary` from the
                // surviving sessions so the project row's session count badge
                // and running mark match the active filter.
                let workspaces = group
                    .workspaces
                    .iter()
                    .filter_map(|workspace| {
                        let mut workspace = workspace.clone();
                        workspace.sessions.retain(keep);
                        (!workspace.sessions.is_empty()).then(|| {
                            workspace.agent_summary =
                                vibex_desktop_model::WorkspaceAgentSummary::from_sessions(
                                    &workspace.sessions,
                                );
                            workspace
                        })
                    })
                    .collect::<Vec<_>>();
                let compact_sessions = group
                    .compact_sessions
                    .iter()
                    .filter(|session| keep(session))
                    .cloned()
                    .collect::<Vec<_>>();
                (!compact_sessions.is_empty()).then(|| SidebarProjectProjection {
                    row_id: group.row_id.clone(),
                    project: group.project.clone(),
                    workspaces,
                    compact_sessions,
                })
            })
            .collect::<Vec<_>>();
        Rc::new(filtered)
    }

    pub(in crate::app) fn sidebar_workspace_groups(
        &mut self,
        query: &str,
    ) -> Rc<Vec<SidebarProjectProjection>> {
        let runtime_id = self.active_sidebar_runtime_id();
        if !self.sessions_loaded && self.sidebar_mirrors.get(&runtime_id).is_some() {
            return self.sidebar_workspace_groups_for_runtime(&runtime_id, query);
        }
        let normalized_query = query.trim().to_lowercase();
        if self.ui_state.sidebar.hierarchy_mode == SidebarHierarchyMode::Detailed
            && self.reconcile_legacy_sidebar_folder_worktree_owners()
        {
            self.invalidate_sidebar_projection_cache();
            self.queue_ui_state();
        }
        if normalized_query.is_empty()
            && let Some(cached) = self.sidebar_store.cached_projection(&runtime_id)
        {
            return cached;
        }

        let (workspaces, sessions) = self.sidebar_visible_workspaces_and_sessions();
        let groups = Rc::new(sidebar_project_projections_with_workspace_order_and_sort(
            &workspaces,
            &sessions,
            &self.workspace_contexts,
            &self.ui_state.sidebar.project_order,
            &self.sidebar_state.row_order,
            self.ui_state.sidebar.session_order_anchored_at_ms,
            &self.ui_state.sidebar.workspace_order,
            &self.sidebar_state.pinned_ids,
            self.ui_state.sidebar.session_sort,
            &normalized_query,
        ));
        if normalized_query.is_empty() && self.sessions_loaded {
            self.sidebar_store
                .store_projection(&runtime_id, groups.clone());
        }
        groups
    }

    pub(in crate::app) fn sidebar_workspace_groups_for_runtime(
        &mut self,
        runtime_id: &str,
        query: &str,
    ) -> Rc<Vec<SidebarProjectProjection>> {
        let is_focal_live = runtime_id == self.active_sidebar_runtime_id()
            && (self.sessions_loaded || self.sidebar_mirrors.get(runtime_id).is_none());
        if is_focal_live {
            return self.sidebar_workspace_groups(query);
        }

        let normalized_query = query.trim().to_lowercase();
        if normalized_query.is_empty()
            && let Some(cached) = self.sidebar_store.cached_projection(runtime_id)
        {
            return cached;
        }

        let Some(mirror) = self.sidebar_mirrors.get(runtime_id) else {
            return Rc::new(Vec::new());
        };
        let (workspaces, sessions, workspace_contexts) = mirror.to_projection_inputs();
        let org_view = self.sidebar_organization_view_for_runtime(runtime_id);
        let groups = Rc::new(sidebar_project_projections_with_workspace_order_and_sort(
            &workspaces,
            &sessions,
            &workspace_contexts,
            &org_view.project_order,
            &org_view.session_order,
            org_view.session_order_anchored_at_ms,
            &org_view.workspace_order,
            &org_view.pinned_session_ids,
            self.ui_state.sidebar.session_sort,
            &normalized_query,
        ));
        if normalized_query.is_empty() {
            self.sidebar_store
                .store_projection(runtime_id, groups.clone());
        }
        groups
    }

    pub(in crate::app) fn sidebar_filtered_groups_for_runtime(
        &mut self,
        runtime_id: &str,
    ) -> Rc<Vec<SidebarProjectProjection>> {
        let is_focal_live = runtime_id == self.active_sidebar_runtime_id()
            && (self.sessions_loaded || self.sidebar_mirrors.get(runtime_id).is_none());
        if is_focal_live {
            return self.sidebar_filtered_groups();
        }

        let groups = self.sidebar_workspace_groups_for_runtime(runtime_id, "");
        let filter = self.sidebar_session_filter;
        if !filter.narrowed() {
            return groups;
        }
        let mut org_view = self.sidebar_organization_view_for_runtime(runtime_id);
        if let Some((focus_rt, focus_sid)) = self.pending_scoped_session_focus.as_ref()
            && focus_rt == runtime_id
        {
            org_view.unread_session_ids.remove(focus_sid.as_str());
        }
        let unread = &org_view.unread_session_ids;
        let pinned = &org_view.pinned_session_ids;
        let today = chrono::Local::now().date_naive();
        let filtered = groups
            .iter()
            .filter_map(|group| {
                let keep = |session: &AgentSession| {
                    let control =
                        self.sidebar_session_control_kind_for_runtime(runtime_id, &session.id);
                    sidebar_session_matches_filter_on_date(
                        session,
                        filter,
                        session.display_state(),
                        unread,
                        pinned,
                        control,
                        today,
                    )
                };
                let workspaces = group
                    .workspaces
                    .iter()
                    .filter_map(|workspace| {
                        let mut workspace = workspace.clone();
                        workspace.sessions.retain(keep);
                        (!workspace.sessions.is_empty()).then(|| {
                            workspace.agent_summary =
                                vibex_desktop_model::WorkspaceAgentSummary::from_sessions(
                                    &workspace.sessions,
                                );
                            workspace
                        })
                    })
                    .collect::<Vec<_>>();
                let compact_sessions = group
                    .compact_sessions
                    .iter()
                    .filter(|session| keep(session))
                    .cloned()
                    .collect::<Vec<_>>();
                (!compact_sessions.is_empty()).then(|| SidebarProjectProjection {
                    row_id: group.row_id.clone(),
                    project: group.project.clone(),
                    workspaces,
                    compact_sessions,
                })
            })
            .collect::<Vec<_>>();
        Rc::new(filtered)
    }

    /// Older sidebar folders only carried a project id. When their complete
    /// contents belong to one worktree, attach them to that worktree so the
    /// detailed hierarchy does not strand the folder beside the worktree cards.
    /// Mixed-worktree folders remain project-scoped and are intentionally left
    /// unchanged.
    pub(in crate::app) fn reconcile_legacy_sidebar_folder_worktree_owners(&mut self) -> bool {
        let runtime_id = self.active_sidebar_runtime_id();
        let inputs = (
            self.sidebar_store.projection_revision(&runtime_id),
            self.sessions.len(),
            self.workspaces.len(),
            self.ui_state.sidebar.organization.folders.len(),
        );
        if self.legacy_folder_reconcile_inputs == Some(inputs) {
            return false;
        }
        self.legacy_folder_reconcile_inputs = Some(inputs);
        // This migration only ever acts on legacy folders, and a sidebar that
        // has none is the common case. Leave before building the indexes below.
        let legacy_folder_ids = self
            .ui_state
            .sidebar
            .organization
            .folders
            .iter()
            .filter_map(|(folder_id, folder)| {
                (folder.project_id.is_some() && folder.workspace_id.is_none())
                    .then_some(folder_id.clone())
            })
            .collect::<Vec<_>>();
        if legacy_folder_ids.is_empty() {
            return false;
        }

        let mut children = BTreeMap::<Option<String>, Vec<SidebarOrganizationItem>>::new();
        for placement in &self.ui_state.sidebar.organization.placements {
            children
                .entry(placement.parent_folder_id.clone())
                .or_default()
                .push(placement.item.clone());
        }

        // Index the workspaces once. Resolving a session's workspace by
        // rescanning the workspace list per session made this migration
        // quadratic in the number of sessions the sidebar holds.
        let mut workspaces_by_id = HashMap::<(String, String), String>::new();
        let mut workspaces_by_root =
            HashMap::<(String, String), Vec<(WorkspaceMode, String)>>::new();
        for (project, workspace) in &self.workspaces {
            let project_id = project.id.as_str().to_string();
            let workspace_id = workspace.id.as_str().to_string();
            workspaces_by_id.insert(
                (project_id.clone(), workspace_id.clone()),
                workspace_id.clone(),
            );
            workspaces_by_root
                .entry((project_id, workspace.root_path.clone()))
                .or_default()
                .push((workspace.mode, workspace_id));
        }

        let mut session_workspaces = BTreeMap::<String, String>::new();
        let session_projects = self
            .sessions
            .iter()
            .map(|session| {
                (
                    session.id.as_str().to_string(),
                    session.project_id.as_str().to_string(),
                )
            })
            .collect::<BTreeMap<_, _>>();
        for session in &self.sessions {
            let project_id = session.project_id.as_str();
            let workspace_id = workspaces_by_id
                .get(&(
                    project_id.to_string(),
                    session.workspace_id.as_str().to_string(),
                ))
                .cloned()
                .or_else(|| {
                    workspaces_by_root
                        .get(&(project_id.to_string(), session.workspace_root.clone()))
                        .and_then(|candidates| {
                            candidates
                                .iter()
                                .find(|(mode, _)| *mode == session.workspace_mode)
                                .map(|(_, workspace_id)| workspace_id.clone())
                        })
                });
            if let Some(workspace_id) = workspace_id {
                session_workspaces.insert(session.id.as_str().to_string(), workspace_id);
            }
        }

        fn collect_folder_sessions(
            folder_id: &str,
            children: &BTreeMap<Option<String>, Vec<SidebarOrganizationItem>>,
            visited_folders: &mut BTreeSet<String>,
            sessions: &mut BTreeSet<String>,
        ) {
            if !visited_folders.insert(folder_id.to_string()) {
                return;
            }
            let parent = Some(folder_id.to_string());
            for item in children.get(&parent).into_iter().flatten() {
                match item {
                    SidebarOrganizationItem::Session(session_id) => {
                        sessions.insert(session_id.clone());
                    }
                    SidebarOrganizationItem::Folder(child_id) => {
                        collect_folder_sessions(child_id, children, visited_folders, sessions);
                    }
                    // A group carries its own worktree owner, so it does not
                    // contribute to the folder's inferred owner.
                    SidebarOrganizationItem::Project(_) | SidebarOrganizationItem::Group(_) => {}
                }
            }
        }

        let mut inferred = BTreeMap::<String, String>::new();
        for folder_id in legacy_folder_ids {
            if !self
                .ui_state
                .sidebar
                .organization
                .folders
                .contains_key(&folder_id)
            {
                continue;
            }
            let folder_project_id = self
                .ui_state
                .sidebar
                .organization
                .folder(&folder_id)
                .and_then(|folder| folder.project_id.as_deref());
            let mut sessions = BTreeSet::new();
            collect_folder_sessions(&folder_id, &children, &mut BTreeSet::new(), &mut sessions);
            let known_session_count = sessions
                .iter()
                .filter(|session_id| session_workspaces.contains_key(*session_id))
                .count();
            let workspace_ids = sessions
                .iter()
                .filter_map(|session_id| session_workspaces.get(session_id))
                .cloned()
                .collect::<BTreeSet<_>>();
            if !sessions.is_empty()
                && known_session_count == sessions.len()
                && workspace_ids.len() == 1
                && sessions.iter().all(|session_id| {
                    session_projects.get(session_id).map(String::as_str) == folder_project_id
                })
            {
                inferred.insert(folder_id, workspace_ids.into_iter().next().unwrap());
            }
        }

        let mut changed = false;
        for (folder_id, workspace_id) in inferred {
            if let Some(folder) = self
                .ui_state
                .sidebar
                .organization
                .folders
                .get_mut(&folder_id)
                && folder.workspace_id.is_none()
            {
                folder.workspace_id = Some(workspace_id);
                changed = true;
            }
        }
        changed
    }

    pub(in crate::app) fn ordered_sidebar_session_projects(&self) -> Vec<(String, String)> {
        self.ordered_sidebar_session_projects_by(self.ui_state.sidebar.session_sort)
    }

    /// [`ordered_sidebar_session_projects`] in one explicit order.
    ///
    /// Reconciliation aligns the persisted placements and must always use the
    /// manual band: a field sort is only a view, and letting it rewrite the
    /// arrangement would lose the drag order the reader returns to.
    pub(in crate::app) fn ordered_sidebar_session_projects_by(
        &self,
        session_sort: SidebarSessionSort,
    ) -> Vec<(String, String)> {
        let (workspaces, sessions) = self.sidebar_visible_workspaces_and_sessions();
        let projected = sidebar_project_projections_with_workspace_order_and_sort(
            &workspaces,
            &sessions,
            &self.workspace_contexts,
            &self.ui_state.sidebar.project_order,
            &self.sidebar_state.row_order,
            self.ui_state.sidebar.session_order_anchored_at_ms,
            &self.ui_state.sidebar.workspace_order,
            &self.sidebar_state.pinned_ids,
            session_sort,
            "",
        );
        let mut projected_scopes = BTreeMap::new();
        let mut seen = BTreeSet::new();
        let mut ordered = Vec::new();
        for group in projected {
            let project_id = group.project.id.as_str().to_string();
            for session in group.compact_sessions {
                let session_id = session.id.as_str().to_string();
                projected_scopes
                    .entry(session_id.clone())
                    .or_insert_with(|| project_id.clone());
                if seen.insert(session_id.clone()) {
                    ordered.push((session_id, project_id.clone()));
                }
            }
        }
        ordered.extend(sessions.iter().filter_map(|session| {
            let session_id = session.id.as_str().to_string();
            seen.insert(session_id.clone()).then(|| {
                let project_id = projected_scopes
                    .get(&session_id)
                    .cloned()
                    .unwrap_or_else(|| session.project_id.as_str().to_string());
                (session_id, project_id)
            })
        }));
        ordered
    }

    /// Session -> owning Worktree, for validating group membership.
    ///
    /// Delegated children are included: they are not navigation rows, but a
    /// group whose member is a child still has to pass the single-Worktree
    /// check rather than being silently dropped.
    pub(in crate::app) fn sidebar_session_workspaces(&self) -> BTreeMap<String, String> {
        let mut workspaces: BTreeMap<String, String> = self
            .sessions
            .iter()
            .map(|session| {
                (
                    session.id.as_str().to_string(),
                    session.workspace_id.as_str().to_string(),
                )
            })
            .collect();
        for session in self.delegated_sessions.values() {
            workspaces
                .entry(session.id.as_str().to_string())
                .or_insert_with(|| session.workspace_id.as_str().to_string());
        }
        workspaces
    }

    /// One session by id, whether it is a navigation root, delegated child, or
    /// side chat.
    pub(in crate::app) fn registered_session(&self, session_id: &str) -> Option<&AgentSession> {
        self.sessions
            .iter()
            .find(|session| session.id.as_str() == session_id)
            .or_else(|| self.delegated_sessions.get(session_id))
            .or_else(|| self.side_chat_sessions_by_id.get(session_id))
    }

    pub(in crate::app) fn registered_session_mut(
        &mut self,
        session_id: &str,
    ) -> Option<&mut AgentSession> {
        self.sessions
            .iter_mut()
            .find(|session| session.id.as_str() == session_id)
            .or_else(|| self.delegated_sessions.get_mut(session_id))
            .or_else(|| self.side_chat_sessions_by_id.get_mut(session_id))
    }

    /// Whether a mutation has taken this session off the sidebar locally and
    /// the runtime has not answered yet.
    ///
    /// A hidden session is one the client removed optimistically, so every
    /// authoritative read and every live snapshot has to keep ignoring it until
    /// the mutation settles. Archiving counts only while it is in flight:
    /// afterwards the session list itself omits the row, and a restore must be
    /// able to put it back. A deletion counts from the click (the id is already
    /// in `pending_session_deletion_ids` before the optimistic removal lands)
    /// and keeps counting after the runtime answers, because that answer makes
    /// the deletion permanent.
    pub(in crate::app) fn session_hidden_from_sidebar(&self, session_id: &str) -> bool {
        self.optimistically_removed_session_ids.contains(session_id)
            || self.pending_session_deletion_ids.contains(session_id)
            || self.deleted_session_ids.contains(session_id)
            || self
                .optimistically_archived_session_ids
                .contains(session_id)
    }

    /// Drops the rows an authoritative read must not put back on the sidebar.
    ///
    /// Every list the runtime answers with goes through here, because a read
    /// issued before a removal landed still describes the removed row.
    pub(in crate::app) fn filter_hidden_sessions(
        &self,
        sessions: Vec<AgentSession>,
    ) -> Vec<AgentSession> {
        sessions
            .into_iter()
            .filter(|session| !self.session_hidden_from_sidebar(session.id.as_str()))
            .collect()
    }

    /// Refreshes bounded metadata pages; histories load only for live panes.
    pub(in crate::app) fn refresh_delegated_sessions(&mut self, cx: &mut Context<Self>) {
        if !self.backend.as_ref().is_some_and(|backend| {
            backend
                .capabilities()
                .agent
                .supports(BackendOperation::AgentTeamRead)
        }) {
            return;
        }
        if self.delegated_refresh_task.is_none() {
            let wake = self.delegated_refresh_wake.clone();
            self.delegated_refresh_task = Some(cx.spawn(
                async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                    loop {
                        let Ok(interval) =
                            entity.read_with(cx, |this, _| this.delegated_refresh_interval())
                        else {
                            break;
                        };
                        // The interval keeps a passive pass passive; a session
                        // the workbench cannot place wakes it instead of waiting
                        // it out, because that is another client's creation
                        // arriving and the sidebar does not have the row yet.
                        // Against a paired runtime the overview wakes it too,
                        // and the interval is only a slow fallback.
                        let woken = tokio::select! {
                            _ = cx.background_executor().timer(interval) => false,
                            _ = wake.notified() => true,
                        };
                        // A paired runtime's pass is paced: a burst of wakes is
                        // one pass per minimum interval, not one per wake.
                        let Ok(wait) = entity.update(cx, |this, cx| {
                            this.remote_reads
                                .delegated_pass_wait(cx.background_executor().now())
                        }) else {
                            break;
                        };
                        if !wait.is_zero() {
                            cx.background_executor().timer(wait).await;
                        }
                        // The pass below reads the tree as it is now, so wakes
                        // that arrived while it waited are answered by it.
                        let _ = futures_util::FutureExt::now_or_never(wake.notified());
                        if entity
                            .update(cx, |this, cx| {
                                if this.delegated_roots_dirty {
                                    this.delegated_roots_dirty = false;
                                    this.request_agent_overview_refresh(
                                        AgentOverviewTrigger::Invalidated,
                                        cx,
                                    );
                                }
                                if woken || this.delegated_fallback_pass_allowed() {
                                    this.refresh_delegated_sessions(cx);
                                }
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                },
            ));
        }
        self.remote_reads.delegated_last_pass_at = Some(cx.background_executor().now());
        // The root page is ownership metadata for rows the sidebar already
        // lists, so it advances by itself instead of waiting behind a footer
        // button: one page per pass keeps the background work flat while the
        // tree fills in, and no reader has to page a list they can already
        // see. Once the cursor is spent the pass refreshes the page it holds.
        let root_page_has_more = self
            .delegated_pages
            .get(&None)
            .is_some_and(|page| page.next_cursor.is_some());
        self.load_delegated_page(None, root_page_has_more, DelegatedPageLoad::Background, cx);
        let parents: Vec<String> = self
            .delegated_pages
            .keys()
            .flatten()
            .filter(|id| !self.delegated_branch_hidden(id))
            .cloned()
            .collect();
        let mut refresh: BTreeSet<String> = parents
            .iter()
            .cycle()
            .skip(self.delegated_refresh_offset.min(parents.len()))
            .take(parents.len().min(16))
            .cloned()
            .collect();
        self.delegated_refresh_offset = if parents.is_empty() {
            0
        } else {
            (self.delegated_refresh_offset + 16) % parents.len()
        };
        if let Some(selected) = self.selected_session_id.as_ref() {
            refresh.insert(selected.as_str().to_string());
        }
        // Split members may be absent from the ordinary ownership-root list.
        // Fetch their path metadata without opening their timelines.
        if let Some(host) = self.active_pane_host() {
            refresh.extend(
                self.pane_host_session_ids(&host)
                    .into_iter()
                    .filter(|id| !self.delegated_tree.contains_key(id))
                    .take(16),
            );
        }
        for parent in refresh {
            self.load_delegated_page(Some(parent), false, DelegatedPageLoad::Background, cx);
        }
    }

    /// How long the delegated pass sleeps when nothing wakes it.
    ///
    /// The embedded runtime answers in process, so its tree keeps the short
    /// cadence that also refreshes per-node progress counts. A paired runtime
    /// pays a `GetSessionTree` round trip per page; its tree is refreshed by
    /// every completed overview, which is what each session update already
    /// causes, and the interval is only a backstop.
    pub(in crate::app) fn delegated_refresh_interval(&self) -> Duration {
        if self.remote_reads.route.is_some() {
            DELEGATED_REMOTE_FALLBACK_INTERVAL
        } else {
            DELEGATED_REFRESH_INTERVAL
        }
    }

    /// Whether an unprompted (timer) pass may read the tree. A paired
    /// runtime's fallback is spent only while the sidebar is on screen.
    pub(in crate::app) fn delegated_fallback_pass_allowed(&self) -> bool {
        self.remote_reads.route.is_none() || self.sidebar_active_visible()
    }

    /// Asks for a delegated-tree pass after the session list changed.
    ///
    /// The embedded runtime walks at once. A paired runtime walks at once
    /// only when its minimum interval has passed; otherwise the pass loop is
    /// woken and runs one trailing pass when the interval allows.
    pub(in crate::app) fn request_delegated_refresh(&mut self, cx: &mut Context<Self>) {
        if self.remote_reads.route.is_none()
            || self.delegated_refresh_task.is_none()
            || self
                .remote_reads
                .delegated_pass_wait(cx.background_executor().now())
                .is_zero()
        {
            self.refresh_delegated_sessions(cx);
        } else {
            self.delegated_refresh_wake.notify_one();
        }
    }

    pub(in crate::app) fn delegated_branch_hidden(&self, session_id: &str) -> bool {
        let mut current = Some(session_id);
        for _ in 0..=16 {
            let Some(id) = current else {
                return false;
            };
            if self.delegated_collapsed_ids.contains(id) {
                return true;
            }
            current = self
                .delegated_tree
                .get(id)
                .and_then(|node| node.parent_session_ref.as_ref())
                .map(|reference| reference.id.as_str());
        }
        true
    }

    pub(in crate::app) fn prune_delegated_cache(&mut self, requested: &Option<String>) {
        let remove: Vec<_> = self
            .delegated_pages
            .keys()
            .flatten()
            .filter(|id| requested.as_ref() != Some(*id) && self.delegated_branch_hidden(id))
            .cloned()
            .collect();
        for id in remove {
            self.delegated_pages.remove(&Some(id));
        }
        let mut retained: BTreeSet<String> = self
            .delegated_pages
            .values()
            .flat_map(|page| page.session_ids.iter().cloned())
            .collect();
        retained.extend(self.delegated_pages.keys().flatten().cloned());
        if let Some(selected) = self.selected_session_id.as_ref() {
            retained.insert(selected.as_str().to_string());
        }
        if let Some(host) = self.active_pane_host() {
            retained.extend(self.pane_host_session_ids(&host));
        }
        retained.extend(
            self.composer_queue
                .iter()
                .map(|message| message.session_id.to_string()),
        );
        retained.extend(self.pending_agent_turn_session_ids.iter().cloned());
        retained.extend(self.auto_continue_session_ids.iter().cloned());
        // A retained child's bounded path remains available for Locate.
        for id in retained.clone() {
            let mut current = self.delegated_tree.get(&id);
            for _ in 0..16 {
                let Some(parent) = current.and_then(|node| node.parent_session_ref.as_ref()) else {
                    break;
                };
                retained.insert(parent.id.clone());
                current = self.delegated_tree.get(&parent.id);
            }
        }
        self.delegated_tree.retain(|id, _| retained.contains(id));
        self.delegated_sessions
            .retain(|id, _| retained.contains(id));
        self.delegated_row_focus.borrow_mut().retain(|id, _| {
            retained.contains(id)
                || self
                    .sessions
                    .iter()
                    .any(|session| session.id.as_str() == id)
        });
    }

    /// Fetches one page of a branch, deduped by the branch itself.
    ///
    /// `trigger` decides only what the reader sees. A background pass never
    /// claims the loading row or rewrites a visible error, because it runs on a
    /// timer rather than because somebody asked.
    pub(in crate::app) fn load_delegated_page(
        &mut self,
        parent: Option<String>,
        more: bool,
        trigger: DelegatedPageLoad,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if !backend
            .capabilities()
            .agent
            .supports(BackendOperation::AgentTeamRead)
            || self
                .delegated_pages
                .get(&parent)
                .is_some_and(|page| page.in_flight)
        {
            return;
        }
        if !self.delegated_pages.contains_key(&parent)
            && self.delegated_pages.len() >= DELEGATED_TREE_BRANCH_LIMIT
        {
            self.prune_delegated_cache(&parent);
            if self.delegated_pages.len() >= DELEGATED_TREE_BRANCH_LIMIT {
                self.delegated_deferred_parent = parent;
                cx.notify();
                return;
            }
        }
        if self.delegated_deferred_parent.as_ref() == parent.as_ref() {
            self.delegated_deferred_parent = None;
        }
        let cursor = more
            .then(|| {
                self.delegated_pages
                    .get(&parent)
                    .and_then(|page| page.next_cursor.clone())
            })
            .flatten();
        if more && cursor.is_none() {
            return;
        }
        let target_count = if more {
            DELEGATED_TREE_PAGE_SIZE
        } else {
            self.delegated_pages
                .get(&parent)
                .map(|page| page.session_ids.len())
                .unwrap_or_default()
                .max(DELEGATED_TREE_PAGE_SIZE)
        };
        let page = self.delegated_pages.entry(parent.clone()).or_default();
        page.in_flight = true;
        if trigger == DelegatedPageLoad::Interactive {
            page.loading = true;
            page.error = None;
        }
        let mut request = vibex_core::SessionTreeRequest {
            parent_session_id: parent
                .as_ref()
                .and_then(|id| VibexSessionId::parse(id).ok()),
            cursor,
            limit: Some(DELEGATED_TREE_PAGE_SIZE),
            include_archived: false,
        };
        let authority = self.ui_state.sidebar.active_authority().to_string();
        let generation = self.delegated_tree_generation;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let mut combined = vibex_core::SessionTreePage::default();
            loop {
                let page = backend.agent().session_tree(request.clone()).await?;
                combined.nodes.extend(page.nodes);
                combined.registry.extend(page.registry);
                combined.ancestors = page.ancestors;
                combined.next_cursor = page.next_cursor;
                combined.has_more = page.has_more;
                if combined.nodes.len() >= target_count
                    || !combined.has_more
                    || combined.next_cursor.is_none()
                    || combined.next_cursor == request.cursor
                {
                    break;
                }
                request.cursor = combined.next_cursor.clone();
            }
            Ok::<_, vibex_backend::BackendError>(combined)
        });
        cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    if this.delegated_tree_generation != generation
                        || this.ui_state.sidebar.active_authority() != authority
                    {
                        return;
                    }
                    // The user may have closed and evicted this branch in flight.
                    let Some(page) = this.delegated_pages.get_mut(&parent) else {
                        return;
                    };
                    let was_loading = page.loading;
                    page.in_flight = false;
                    page.loading = false;
                    let changed = match outcome {
                        Ok(Ok(result)) => this.apply_delegated_page(parent, more, result, cx),
                        Ok(Err(error)) => {
                            this.record_delegated_page_failure(&parent, trigger, error.message)
                        }
                        Err(error) => {
                            this.record_delegated_page_failure(&parent, trigger, error.to_string())
                        }
                    };
                    if was_loading || changed {
                        cx.notify();
                    }
                });
            },
        )
        .detach();
    }
}
