use super::timeline_surface_state::{
    handle_timeline_wheel_bubble, try_smooth_discrete_timeline_wheel,
};
use super::*;

impl VibexWorkbench {
    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn render_provider_model_groups(
        &mut self,
        agent_id: &AgentId,
        catalog: &SessionRuntimeOptionCatalog,
        selected: Option<&SessionRuntimeSelection>,
        preferred: Option<&SessionRuntimeSelection>,
        search: Entity<InputState>,
        new_session: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let query = normalized_session_search_query(search.read(cx).value().as_ref());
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
        let groups = runtime_provider_groups_for_query(
            catalog,
            &agent_ids,
            &query,
            favorites_view,
            &favorites,
            preferred,
            &self.ui_state.composer.runtime_selections_by_model,
            &self.ui_state.composer.runtime_selection_usage,
            &self.ui_state.composer.route_group_order,
        );
        let provider_scroll = self.runtime_provider_scroll.clone();
        let workbench = cx.weak_entity();
        let keyboard_selection = self.runtime_provider_keyboard_selection.clone();
        let menu_prefix = if new_session {
            "new-session"
        } else {
            "composer"
        };
        let rest_background = runtime_menu_rest_background(cx);
        let highlight_background = runtime_menu_highlight_background(cx);
        let selected_background = runtime_menu_selected_background(cx);
        let hairline = runtime_menu_hairline(cx);
        let searching = !query.trim().is_empty();
        let collapsed = self.runtime_provider_collapsed_groups.clone();
        let profiles = self.runtime_provider_profiles.clone();
        let mut group_keys = Vec::new();
        let mut accordion = Accordion::new(format!("{menu_prefix}-runtime-provider-accordion"))
            .multiple(true)
            .bordered(false)
            .w_full()
            .h_auto()
            .flex_none();

        // Route groups are one row each: their name *is* the model an Agent
        // asks for, so there is no second model to choose once the group is
        // picked. They are drawn inside the same accordion only to keep the
        // frequency order the whole list shares; the item is disabled and the
        // title itself is the selectable row, so nothing folds.
        let mut route_keys = BTreeSet::new();
        for group in &groups {
            let heading_key = format!(
                "{menu_prefix}-runtime-provider-heading:{}:{}",
                group.agent_id.as_str(),
                group.source.source.id()
            );
            let group_key = runtime_provider_group_key(group);
            group_keys.push(group_key.clone());
            let direct = group.source.kind == RuntimeAuthSourceKind::ModelRoute;
            if direct {
                route_keys.insert(group_key.clone());
            }
            let open = !direct && (searching || !collapsed.contains(&group_key));
            let auth_agent_id = group.agent_id.clone();
            let auth_source = group.source.source.clone();
            let heading_label = if favorites_view {
                format!(
                    "{} · {}",
                    runtime_agent_label(&self.agent_snapshots, &group.agent_id),
                    group.source_label
                )
            } else {
                group.source_label.clone()
            };
            if direct {
                let choice = group.choices.first().cloned();
                let is_selected = choice.as_ref().is_some_and(|choice| {
                    selected.is_some_and(|selected| {
                        choice.selection.agent_id == selected.agent_id
                            && choice.selection.auth_source == selected.auth_source
                            && choice.selection.model == selected.model
                    })
                });
                let keyboard_selected = choice.as_ref().is_some_and(|choice| {
                    keyboard_selection.as_ref().is_some_and(|selection| {
                        runtime_selection_identity_matches(&choice.selection, selection)
                    })
                });
                let highlighted =
                    keyboard_selected || (is_selected && keyboard_selection.is_none());
                let row_id = format!("{menu_prefix}-runtime-route:{group_key}");
                // The row paints its own hover wash. It cannot lean on the
                // accordion item's `.hover(...)` style: the item is disabled so
                // nothing folds, and the framework only installs that style on
                // a trigger it lets the reader click. The item therefore keeps
                // the rest fill, and the pointer's wash rides on the row below.
                let background = if is_selected {
                    selected_background
                } else if highlighted {
                    highlight_background
                } else {
                    hover_blend(&row_id, rest_background, highlight_background)
                };
                let heading_body = || {
                    div()
                        .w_full()
                        .h(px(COMPOSER_RUNTIME_GROUP_HEADING_HEIGHT))
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(runtime_provider_group_icon(group, &profiles, cx))
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .text_size(type_scale::menu_body())
                                .font_semibold()
                                .text_color(cx.theme().foreground.opacity(0.84))
                                .child(heading_label),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_size(type_scale::menu_subline())
                                .text_color(cx.theme().muted_foreground)
                                .child(group.status.clone()),
                        )
                };
                let title = match choice {
                    None => heading_body().into_any_element(),
                    Some(choice) => {
                        let click_selection = choice.selection.clone();
                        let reveal_selection = choice.selection.clone();
                        let reveal_workbench = workbench.clone();
                        let reveal_scroll = provider_scroll.clone();
                        let favorite_agent_id = choice.selection.agent_id.clone();
                        let favorite_auth_source = choice.selection.auth_source.clone();
                        let favorite_model_key =
                            runtime_model_selection_key(&choice.selection.model);
                        let is_favorite = is_runtime_model_favorite(
                            &favorites,
                            &favorite_agent_id,
                            &favorite_auth_source,
                            &favorite_model_key,
                        );
                        heading_body()
                            .id(SharedString::from(row_id.clone()))
                            .cursor_pointer()
                            .on_hover(hover_listener(cx.entity_id(), row_id.clone()))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if new_session {
                                    this.choose_new_session_runtime(
                                        click_selection.clone(),
                                        window,
                                        cx,
                                    );
                                } else {
                                    this.choose_runtime_selection(
                                        ComposerTarget::Session,
                                        click_selection.clone(),
                                        window,
                                        cx,
                                    );
                                }
                            }))
                            .when(is_selected, |this| {
                                this.child(Icon::new(IconName::Check).size(px(14.0)))
                            })
                            .child(runtime_menu_star_toggle(
                                row_id.clone(),
                                is_favorite,
                                cx.listener(move |this, _, _, cx| {
                                    this.toggle_runtime_model_favorite(
                                        &favorite_agent_id,
                                        &favorite_auth_source,
                                        &favorite_model_key,
                                        cx,
                                    )
                                }),
                                cx.entity_id(),
                                cx,
                            ))
                            .on_prepaint(move |bounds, window, cx| {
                                let should_reveal = reveal_workbench
                                    .update(cx, |this, _| {
                                        this.runtime_provider_reveal_selection
                                            .take_if(|selection| {
                                                runtime_selection_identity_matches(
                                                    selection,
                                                    &reveal_selection,
                                                )
                                            })
                                            .is_some()
                                            || std::mem::take(
                                                &mut this.runtime_provider_scroll_to_selection,
                                            )
                                    })
                                    .unwrap_or(false);
                                if should_reveal {
                                    scroll_row_into_view(&reveal_scroll, bounds, window);
                                }
                            })
                            .into_any_element()
                    }
                };
                accordion = accordion.item(move |item| {
                    item.disabled(true)
                        .open(false)
                        .with_size(gpui_component::Size::XSmall)
                        .bg(background)
                        .border_b_0()
                        .rounded(px(6.0))
                        .title(title)
                });
                continue;
            }
            let heading = div()
                .w_full()
                .h(px(COMPOSER_RUNTIME_GROUP_HEADING_HEIGHT))
                .flex_none()
                .flex()
                .items_center()
                .gap_2()
                .child(runtime_provider_group_icon(group, &profiles, cx))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .text_size(type_scale::menu_body())
                        .font_semibold()
                        .text_color(cx.theme().foreground.opacity(0.84))
                        .child(heading_label),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(type_scale::menu_subline())
                        .text_color(cx.theme().muted_foreground)
                        .child(group.status.clone()),
                );
            let mut rows = group
                .choices
                .iter()
                .cloned()
                .map(|choice| {
                    let is_selected = selected.is_some_and(|selected| {
                        choice.selection.agent_id == selected.agent_id
                            && choice.selection.auth_source == selected.auth_source
                            && choice.selection.model == selected.model
                    });
                    let keyboard_selected = keyboard_selection.as_ref().is_some_and(|selection| {
                        runtime_selection_identity_matches(&choice.selection, selection)
                    });
                    let highlighted =
                        keyboard_selected || (is_selected && keyboard_selection.is_none());
                    // Only the highlighted row may consume the reveal requests;
                    // otherwise the first painted row would steal them.
                    let should_reveal_row = highlighted;
                    let reveal_workbench = workbench.clone();
                    let reveal_selection = choice.selection.clone();
                    let reveal_scroll = provider_scroll.clone();
                    let model_key = runtime_model_selection_key(&choice.selection.model);
                    let row_id = format!(
                        "{menu_prefix}-runtime-grouped-model:{}:{}",
                        choice.selection.auth_source.id(),
                        model_key
                    );
                    let selection = choice.selection;
                    let click_selection = selection.clone();
                    let favorite_agent_id = selection.agent_id.clone();
                    let favorite_auth_source = selection.auth_source.clone();
                    let favorite_model_key = model_key.clone();
                    let is_favorite = is_runtime_model_favorite(
                        &favorites,
                        &favorite_agent_id,
                        &favorite_auth_source,
                        &favorite_model_key,
                    );
                    let icon = selection
                        .model_id()
                        .and_then(|model_id| {
                            model_brand_icon(
                                model_id,
                                px(16.0),
                                Some(cx.theme().foreground.opacity(0.88)),
                            )
                        })
                        .unwrap_or_else(|| {
                            new_session_selector_icon(
                                "icons/vibex/sparkles.svg",
                                theme::semantic_color("chart-2", cx.theme().is_dark()),
                            )
                        });
                    let background = if is_selected {
                        selected_background
                    } else if highlighted {
                        highlight_background
                    } else {
                        hover_blend(&row_id, rest_background, highlight_background)
                    };
                    let mut row = div()
                        .id(SharedString::from(row_id.clone()))
                        .w_full()
                        .h(px(COMPOSER_RUNTIME_AGENT_PROFILE_ROW_HEIGHT))
                        .flex_none()
                        .pl(px(28.0))
                        .pr_2()
                        .flex()
                        .items_center()
                        .gap_2()
                        .rounded(px(6.0))
                        .bg(background)
                        .cursor_pointer()
                        .on_hover(hover_listener(cx.entity_id(), row_id.clone()))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if new_session {
                                this.choose_new_session_runtime(
                                    click_selection.clone(),
                                    window,
                                    cx,
                                );
                            } else {
                                this.choose_runtime_selection(
                                    ComposerTarget::Session,
                                    click_selection.clone(),
                                    window,
                                    cx,
                                );
                            }
                        }))
                        .child(icon)
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .text_size(type_scale::menu_row())
                                .font_medium()
                                .text_color(cx.theme().foreground)
                                .child(choice.label.clone()),
                        )
                        .when(is_selected, |this| {
                            this.child(Icon::new(IconName::Check).size(px(14.0)))
                        })
                        .child(runtime_menu_star_toggle(
                            row_id.clone(),
                            is_favorite,
                            cx.listener(move |this, _, _, cx| {
                                this.toggle_runtime_model_favorite(
                                    &favorite_agent_id,
                                    &favorite_auth_source,
                                    &favorite_model_key,
                                    cx,
                                )
                            }),
                            cx.entity_id(),
                            cx,
                        ));
                    row = row.on_prepaint(move |bounds, window, cx| {
                        if !should_reveal_row {
                            return;
                        }
                        let should_reveal = reveal_workbench
                            .update(cx, |this, _| {
                                this.runtime_provider_reveal_selection
                                    .take_if(|selection| {
                                        runtime_selection_identity_matches(
                                            selection,
                                            &reveal_selection,
                                        )
                                    })
                                    .is_some()
                                    || std::mem::take(
                                        &mut this.runtime_provider_scroll_to_selection,
                                    )
                            })
                            .unwrap_or(false);
                        if should_reveal {
                            scroll_row_into_view(&reveal_scroll, bounds, window);
                        }
                    });
                    row.into_any_element()
                })
                .collect::<Vec<_>>();
            // An account that cannot authenticate has nothing to list, so its
            // sign-in action is the group's only row. Keeping it in the body
            // instead of the accordion header avoids a focusable button nested
            // inside the header's own trigger.
            if group.can_authenticate {
                rows.insert(
                    0,
                    Button::new(format!("{heading_key}:sign-in"))
                        .small()
                        .ghost()
                        .w_full()
                        .h(px(COMPOSER_RUNTIME_AGENT_PROFILE_ROW_HEIGHT))
                        .px_2()
                        .justify_start()
                        .rounded(px(6.0))
                        .icon(Icon::new(IconName::User).size(px(14.0)))
                        .label(locale::text("Sign in", "登录", "登入"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if new_session {
                                this.navigate_new_session_runtime_menu(
                                    ComposerRuntimeMenuView::Authentication,
                                    Some(auth_source.clone()),
                                    cx,
                                );
                            } else {
                                this.navigate_composer_runtime_menu(
                                    ComposerRuntimeMenuView::Authentication,
                                    Some(auth_agent_id.clone()),
                                    Some(auth_source.clone()),
                                    cx,
                                );
                            }
                            this.load_runtime_authentication_menu(
                                auth_agent_id.clone(),
                                auth_source.clone(),
                                cx,
                            );
                        }))
                        .into_any_element(),
                );
            }
            let body = v_flex().w_full().pt(px(4.0)).children(rows);
            let rest = rest_background;
            accordion = accordion.item(move |item| {
                item.open(open)
                    .with_size(gpui_component::Size::XSmall)
                    .bg(rest)
                    .border_b_0()
                    .rounded(px(6.0))
                    .hover(move |style| style.bg(highlight_background).rounded(px(6.0)))
                    .title(heading)
                    .child(body)
            });
        }

        if !group_keys.is_empty() && !searching {
            let collapsed_workbench = workbench.clone();
            let all_keys = group_keys.clone();
            let route_keys = route_keys.clone();
            accordion = accordion.on_toggle_click(move |open_indices, _, cx| {
                let next = all_keys
                    .iter()
                    .enumerate()
                    .filter(|(index, key)| {
                        !open_indices.contains(index) && !route_keys.contains(*key)
                    })
                    .map(|(_, key)| key.clone())
                    .collect::<BTreeSet<_>>();
                let _ = collapsed_workbench.update(cx, |this, cx| {
                    if this.runtime_provider_collapsed_groups != next {
                        this.runtime_provider_collapsed_groups = next;
                        cx.notify();
                    }
                });
            });
        }

        let agent_row = self.render_runtime_agent_row(catalog, agent_id, new_session, cx);
        let model_picker_update = if self.local_authority().is_some()
            && !favorites_view
            && self.agent_update_surfaces_enabled()
        {
            agent_updates::model_picker_update_item(&self.agent_update.snapshot, agent_id).cloned()
        } else {
            None
        };

        v_flex()
            .h_full()
            .min_h_0()
            .child(agent_row)
            .child(
                h_flex()
                    .w_full()
                    .h(px(COMPOSER_RUNTIME_SEARCH_ROW_HEIGHT))
                    .flex_none()
                    .items_center()
                    .pl(px(4.0))
                    .pr(px(8.0))
                    .border_b_1()
                    .border_color(hairline)
                    .child({
                        // `Input` binds up/down/enter/escape as actions in its own key
                        // context, and gpui dispatches bindings before key listeners, so
                        // navigation has to be captured as those actions rather than as a
                        // raw key-down listener. The listeners live on the search frame
                        // itself: an extra wrapper element would sit between the flex row
                        // and the `w_full` input and collapse the field's width.
                        let nav_context = RuntimeProviderNavContext {
                            agent_id: agent_id.clone(),
                            catalog: catalog.clone(),
                            selected: selected.cloned(),
                            preferred: preferred.cloned(),
                            search: search.clone(),
                            new_session,
                        };
                        let focus_search = search.clone();
                        let focus_workbench = workbench.clone();
                        div()
                            .h_full()
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .items_center()
                            .capture_action({
                                let nav_context = nav_context.clone();
                                cx.listener(move |this, _: &InputMoveUp, window, cx| {
                                    this.handle_runtime_provider_model_nav(
                                        RuntimeProviderNav::Previous,
                                        &nav_context,
                                        window,
                                        cx,
                                    )
                                })
                            })
                            .capture_action({
                                let nav_context = nav_context.clone();
                                cx.listener(move |this, _: &InputMoveDown, window, cx| {
                                    this.handle_runtime_provider_model_nav(
                                        RuntimeProviderNav::Next,
                                        &nav_context,
                                        window,
                                        cx,
                                    )
                                })
                            })
                            .capture_action({
                                let nav_context = nav_context.clone();
                                cx.listener(move |this, _: &InputEnter, window, cx| {
                                    this.handle_runtime_provider_model_nav(
                                        RuntimeProviderNav::Apply,
                                        &nav_context,
                                        window,
                                        cx,
                                    )
                                })
                            })
                            .capture_action({
                                let nav_context = nav_context.clone();
                                cx.listener(move |this, _: &InputEscape, window, cx| {
                                    this.handle_runtime_provider_model_nav(
                                        RuntimeProviderNav::Dismiss,
                                        &nav_context,
                                        window,
                                        cx,
                                    )
                                })
                            })
                            // The popover focuses its own panel when it opens, so the search
                            // field has to claim focus once the provider/model layer is on
                            // screen; without it neither typing nor arrow keys reach here.
                            // Defer the focus move until after prepaint so the current frame
                            // does not report a second accessibility focus node (which panics
                            // in debug builds whenever UIA / AccessKit is active).
                            .on_prepaint(move |_, window, cx| {
                                let claim_focus = focus_workbench
                                    .update(cx, |this, _| {
                                        std::mem::take(
                                            &mut this.runtime_provider_search_focus_pending,
                                        )
                                    })
                                    .unwrap_or(false);
                                if claim_focus {
                                    let focus_workbench = focus_workbench.clone();
                                    let focus_search = focus_search.clone();
                                    window.defer(cx, move |window, cx| {
                                        let still_open = focus_workbench
                                            .read_with(cx, |this, _| {
                                                let (menu_open, menu_view) = if new_session {
                                                    (
                                                        this.new_session_runtime_menu_open,
                                                        this.new_session_runtime_menu_view,
                                                    )
                                                } else {
                                                    (
                                                        this.composer_runtime_menu_open,
                                                        this.composer_runtime_menu_view,
                                                    )
                                                };
                                                menu_open
                                                    && this.runtime_menu_closing_since.is_none()
                                                    && matches!(
                                                        menu_view,
                                                        ComposerRuntimeMenuView::AuthSource
                                                    )
                                            })
                                            .unwrap_or(false);
                                        if still_open
                                            && !focus_search
                                                .read(cx)
                                                .focus_handle(cx)
                                                .is_focused(window)
                                        {
                                            focus_search
                                                .update(cx, |input, cx| input.focus(window, cx));
                                        }
                                    });
                                }
                            })
                            .child(
                                Input::new(&search)
                                    .small()
                                    .w_full()
                                    .appearance(false)
                                    .text_size(type_scale::menu_body())
                                    .prefix(
                                        h_flex().h_full().items_center().child(
                                            Icon::new(IconName::Search)
                                                .size(px(14.0))
                                                .flex_none()
                                                .text_color(
                                                    cx.theme().muted_foreground.opacity(0.7),
                                                ),
                                        ),
                                    ),
                            )
                    }),
            )
            .child(
                v_flex()
                    .id("runtime-provider-model-scroll")
                    .min_h_0()
                    .flex_1()
                    .px(px(6.0))
                    .py(px(6.0))
                    // The group headings end in a chevron and the model rows
                    // in a check, both flush with this region's edge.
                    .scroll_gutter()
                    .track_scroll(&provider_scroll)
                    // `overflow_y_scrollbar()` wraps the element in a
                    // `Scrollable` whose inner div carries its own keyed
                    // handle, so `track_scroll` would track a handle that
                    // never scrolls. Plain overflow keeps `provider_scroll`
                    // as the real scroll driver for keyboard reveal.
                    .overflow_y_scroll()
                    .pinned_scrollbar(&provider_scroll, ScrollbarAxis::Vertical)
                    .when(groups.is_empty(), |this| {
                        this.child(if query.is_empty() {
                            runtime_menu_empty_state(favorites_view, cx)
                        } else {
                            runtime_menu_search_empty_state(&query, cx)
                        })
                    })
                    .child(accordion),
            )
            .child(
                v_flex()
                    .w_full()
                    .flex_none()
                    .when_some(model_picker_update, |this, item| {
                        let update_workbench = workbench.clone();
                        this.child(runtime_menu_separator(cx)).child(
                            agent_updates::render_model_picker_update_row(
                                &item,
                                menu_prefix,
                                move |action, _window, cx| {
                                    let _ = update_workbench.update(cx, |this, cx| {
                                        this.handle_agent_update_panel_action(action, cx);
                                    });
                                },
                                cx,
                            ),
                        )
                    })
                    .child(runtime_menu_separator(cx))
                    .child(
                        h_flex().w_full().p(px(6.0)).child(
                            div()
                                .id(if new_session {
                                    "new-session-runtime-configure-agent"
                                } else {
                                    "composer-runtime-configure-agent"
                                })
                                .w_full()
                                .h(px(24.0))
                                .px_3()
                                .flex()
                                .items_center()
                                .gap_1()
                                .rounded(px(6.0))
                                .cursor_pointer()
                                .text_size(type_scale::menu_row())
                                .text_color(cx.theme().secondary_foreground)
                                .bg(hover_blend(
                                    "runtime-configure-agent",
                                    rest_background,
                                    highlight_background,
                                ))
                                .on_hover(hover_listener(cx.entity_id(), "runtime-configure-agent"))
                                .on_click(cx.listener({
                                    let agent_id = agent_id.clone();
                                    move |this, _, _, cx| {
                                        this.open_agent_auth_management(agent_id.clone(), cx)
                                    }
                                }))
                                .child(Icon::new(IconName::Settings).size(px(14.0)))
                                .child(locale::text("Configure Agent", "配置 Agent", "配置 Agent")),
                        ),
                    ),
            )
            .into_any_element()
    }

    /// Prominent badge shown in the bottom-right transport slot when the New
    /// Session home page is in Plugin Creation Mode (replaces the Vibex
    /// interface / Native terminal switch and lets the user edit or exit).
    pub(in crate::app) fn render_new_session_plugin_authoring_badge(
        &self,
        draft: &PluginAuthoringDraft,
        is_dark: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let primary = cx.theme().primary;
        let template_label = plugin_authoring_template_label(draft.template);
        let title = draft.display_title();
        let mode_label = locale::text_filled(
            "Plugin creation · {slug}",
            "插件创作模式 · {slug}",
            "外掛創作模式 · {slug}",
            &[("slug", draft.slug.clone())],
        );
        let edit_tooltip = locale::text_filled(
            "{title} ({template}) · {path}\nClick to edit plugin settings. Files are created only when you send your first prompt.",
            "{title}（{template}）· {path}\n点击调整模板、标识或保存目录；发送第一条需求时才会创建工程文件。",
            "{title}（{template}）· {path}\n點擊調整範本、識別碼或儲存目錄；送出第一則需求時才會建立專案檔案。",
            &[
                ("title", title),
                ("template", template_label.to_owned()),
                ("path", draft.target_dir_display.clone()),
            ],
        );
        let exit_tooltip = locale::text(
            "Exit plugin creation mode",
            "退出插件创作模式",
            "退出外掛創作模式",
        );
        h_flex()
            .id("new-session-plugin-authoring-mode")
            .h(px(28.0))
            .pl(px(8.0))
            .pr(px(3.0))
            .gap(px(4.0))
            .items_center()
            .rounded(px(8.0))
            .bg(primary.opacity(if is_dark { 0.16 } else { 0.10 }))
            .border_1()
            .border_color(primary.opacity(if is_dark { 0.50 } else { 0.36 }))
            .child(
                Button::new("new-session-plugin-authoring-edit")
                    .xsmall()
                    .ghost()
                    .compact()
                    .h(px(22.0))
                    .px(px(2.0))
                    .tooltip(edit_tooltip)
                    .disabled(self.agent_action_pending)
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(5.0))
                            .child(
                                Icon::default()
                                    .path("icons/vibex/sparkles.svg")
                                    .size(px(12.5))
                                    .text_color(primary),
                            )
                            .child(
                                div()
                                    .max_w(px(200.0))
                                    .truncate()
                                    .text_size(px(11.5))
                                    .font_medium()
                                    .text_color(primary)
                                    .child(mode_label),
                            ),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.reopen_plugin_authoring_config(cx);
                    })),
            )
            .child(div().h(px(12.0)).w(px(1.0)).bg(primary.opacity(0.28)))
            .child(
                Button::new("new-session-plugin-authoring-exit")
                    .xsmall()
                    .ghost()
                    .compact()
                    .size(px(22.0))
                    .icon(
                        Icon::new(IconName::Close)
                            .size(px(11.0))
                            .text_color(primary),
                    )
                    .tooltip(exit_tooltip)
                    .disabled(self.agent_action_pending)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.exit_new_session_plugin_authoring(window, cx);
                    })),
            )
            .into_any_element()
    }

    /// The new-session transport switch.
    ///
    /// The choice is made once, here, because it is not a preference a session
    /// can change later: a terminal-mode session is born in its PTY and the
    /// Agent owns the conversation inside it.
    ///
    /// The switch is drawn only when the Agent offers both interfaces. An Agent
    /// this release cannot run in a terminal has one interface, not a choice
    /// between two: a lone, permanently disabled "Native terminal" segment
    /// advertised a mode it could never select, so the control is left out and
    /// the page simply is the interface mode.
    ///
    /// When it is drawn, the two modes are one control: the component's
    /// "Filling Space" segmented [`TabBar`], where every tab takes an equal
    /// share of the bar, so the pair reads as a choice rather than as two
    /// unrelated buttons. An icon pair says "Vibex draws it" against "the Agent
    /// draws it". Each tooltip names what the mode gains and what it gives up:
    /// the interface keeps Vibex's extensions, while the Agent's own TUI cannot
    /// receive them.
    pub(in crate::app) fn render_new_session_transport_switch(
        &self,
        agent_id: Option<&AgentId>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !new_session_terminal_mode_available(agent_id) {
            return None;
        }
        // Terminal mode can only carry a Provider Profile: the profile is what
        // becomes the child's environment. An Agent account is a credential the
        // ACP adapter holds, and the native CLI has no way to receive it, so it
        // would start on the user's own login instead — silently answering from
        // a different provider than the one this page shows.
        let profile_backed = self
            .new_session_runtime_selection
            .as_ref()
            .is_some_and(|selection| selection.provider_profile_id().is_some());
        // Each Agent remembers its own transport choice. The bar can only raise
        // a segment the page can create, so the stored mode is read through the
        // effective choice instead.
        let stored = self
            .ui_state
            .session
            .remembered_new_session_transport(agent_id);
        let current = effective_new_session_transport(stored, agent_id);
        let switch_agent_id = agent_id.cloned();
        // Each segment says what the reader gets and what they give up: the
        // interface keeps Vibex's extensions, the Agent's own TUI is complete
        // without them.
        let vibex_interface_tooltip = crate::locale::text(
            "Vibex renders GUI sessions and supports Vibex extensions.",
            "由 Vibex 界面渲染 GUI 会话，支持 Vibex 提供的扩展功能。",
            "由 Vibex 介面繪製 GUI 會話，支援 Vibex 提供的擴充功能。",
        )
        .to_string();
        // The terminal's own description leads; the profile prerequisite
        // follows on a line of its own, because it only applies while the page
        // has no Provider Profile to hand the CLI.
        let terminal_description = crate::locale::text(
            "Uses the Agent TUI's native terminal session. Full-featured, but lacks Vibex extensions.",
            "使用 Agent TUI 原生终端会话，功能完整，但缺少 Vibex 扩展能力。",
            "使用 Agent TUI 原生終端會話，功能完整，但缺少 Vibex 擴充能力。",
        );
        let terminal_tooltip = if profile_backed {
            terminal_description.to_string()
        } else {
            format!(
                "{terminal_description}\n{}",
                crate::locale::text(
                    "Terminal mode can only receive credentials from a Provider Profile. Choose one here, or the CLI uses its own login.",
                    "终端模式只能通过供应商配置注入凭据。请在本页选择一个，否则 CLI 会使用它自己的登录态。",
                    "終端模式只能透過供應商設定注入憑證。請在本頁選擇一個，否則 CLI 會使用它自己的登入狀態。",
                ),
            )
        };
        let options = [
            (
                NewSessionTransport::Acp,
                IconName::LayoutDashboard,
                crate::locale::text("Vibex interface", "Vibex 界面", "Vibex 介面"),
                vibex_interface_tooltip,
            ),
            (
                NewSessionTransport::Terminal,
                IconName::SquareTerminal,
                crate::locale::text("Native terminal", "原生终端", "原生終端"),
                terminal_tooltip,
            ),
        ];
        let selected_index = options
            .iter()
            .position(|(mode, ..)| *mode == current)
            .unwrap_or(0);
        let modes: Vec<NewSessionTransport> = options.iter().map(|(mode, ..)| *mode).collect();
        Some(
            // The kit's segmented bar paints the track and the raised chip, so
            // the switch only contributes its tabs. Each tab is `flex_1`, which
            // is what makes the two modes fill the bar as equal halves.
            TabBar::new("new-session-transport")
                .segmented()
                .small()
                .h(px(28.0))
                .selected_index(selected_index)
                .children(options.into_iter().map(|(_, icon, label, tooltip)| {
                    // The kit's `prefix` slot pins the mark to the tab's leading
                    // edge, which pushed the icon away from the label it belongs
                    // to; the tab's own child keeps them one centred group.
                    Tab::new()
                        .flex_1()
                        .aria_label(label)
                        .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
                        .child(
                            h_flex()
                                .items_center()
                                .justify_center()
                                .gap(px(5.0))
                                .child(Icon::new(icon).size(px(12.0)))
                                .child(div().text_size(px(11.0)).child(label)),
                        )
                }))
                .on_click(cx.listener(move |this, index: &usize, _, cx| {
                    let Some(mode) = modes.get(*index).copied() else {
                        return;
                    };
                    let target_agent_id = switch_agent_id
                        .as_ref()
                        .or(this.new_session_agent_id.as_ref())
                        .cloned();
                    let already_recorded = target_agent_id.as_ref().is_none_or(|agent_id| {
                        this.ui_state
                            .session
                            .new_session_transports_by_agent
                            .get(agent_id)
                            == Some(&mode)
                    });
                    if this.ui_state.session.new_session_transport == mode && already_recorded {
                        return;
                    }
                    if let Some(agent_id) = target_agent_id {
                        this.ui_state
                            .session
                            .new_session_transports_by_agent
                            .insert(agent_id, mode);
                    }
                    this.ui_state.session.new_session_transport = mode;
                    this.queue_ui_state();
                    cx.notify();
                }))
                .into_any_element(),
        )
    }

    pub(in crate::app) fn render_new_session_runtime_cascade(
        &mut self,
        selection: Option<SessionRuntimeSelection>,
        catalog: Option<Arc<SessionRuntimeOptionCatalog>>,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let no_configuration = locale::text("No configuration", "暂无配置", "暫無配置");
        let selected_option = selection.as_ref().and_then(|selection| {
            catalog.as_ref()?.options.iter().find(|option| {
                option.selection.agent_id == selection.agent_id
                    && option.selection.auth_source == selection.auth_source
                    && option.selection.model == selection.model
            })
        });
        let selected_runtime_label = selection
            .as_ref()
            .map(|selection| runtime_provider_model_label(selected_option, selection))
            .unwrap_or_else(|| no_configuration.to_string());
        let tooltip = format!(
            "{}: {selected_runtime_label}",
            locale::text(
                "Authentication source / Model",
                "认证方式 / 模型",
                "認證方式 / 模型",
            )
        );
        let model_icon = selection
            .as_ref()
            .and_then(|selection| {
                selection.model_id().and_then(|model_id| {
                    model_brand_icon(
                        model_id,
                        px(16.0),
                        Some(cx.theme().foreground.opacity(0.88)),
                    )
                })
            })
            .unwrap_or_else(|| {
                new_session_selector_icon(
                    "icons/vibex/database.svg",
                    theme::semantic_color("chart-2", cx.theme().is_dark()),
                )
            });
        let content =
            runtime_selector_dropdown_content(model_icon, selected_runtime_label, compact, cx);
        // The cascade is pointed at whatever `selection` holds — the chip when
        // one is being tuned — so the Agent it lists must come from there too.
        // Reading the page's Agent listed the page's providers under a trigger
        // that showed the chip's, and choosing one left the chip's Agent
        // unchanged.
        let agent_id = selection
            .as_ref()
            .map(|selection| selection.agent_id.clone())
            .or_else(|| self.new_session_agent_id.clone());
        let mut auth_source_choices = agent_id
            .as_ref()
            .and_then(|agent_id| {
                catalog
                    .as_ref()
                    .map(|catalog| runtime_auth_sources_for_agent(catalog, agent_id))
            })
            .unwrap_or_default();
        auth_source_choices
            .sort_by_key(|source| !matches!(source.kind, RuntimeAuthSourceKind::AgentAccount));
        let menu_auth_source = self
            .new_session_runtime_menu_auth_source
            .clone()
            .or_else(|| {
                selection
                    .as_ref()
                    .map(|selection| selection.auth_source.clone())
            });
        let preferred_model_selection = agent_id
            .as_ref()
            .and_then(|agent_id| self.preferred_new_session_runtime_for_agent(agent_id));
        let model_choices = match (
            catalog.as_ref(),
            agent_id.as_ref(),
            menu_auth_source.as_ref(),
        ) {
            (Some(catalog), Some(agent_id), Some(auth_source)) => runtime_model_choices(
                catalog,
                agent_id,
                auth_source,
                preferred_model_selection.as_ref(),
                &self.ui_state.composer.runtime_selections_by_model,
            ),
            _ => Vec::new(),
        };
        let menu_view = self.new_session_runtime_menu_view;
        let menu_width = (self.last_visibility.layout.viewport_width as f32 - 32.0)
            .clamp(220.0, COMPOSER_RUNTIME_MENU_WIDTH);
        let viewport_height = self.last_visibility.layout.viewport_height as f32;
        // Fixed height: the panel must not resize while the user types or
        // switches Agent, so it always asks for the full cap and lets the
        // list scroll inside. `composer_runtime_menu_placement` still clamps
        // to the space actually available around the trigger.
        let menu_placement = composer_runtime_menu_placement(
            self.new_session_composer_geometry.runtime_trigger_bounds,
            viewport_height,
            NEW_SESSION_RUNTIME_MENU_MAX_HEIGHT,
            NEW_SESSION_RUNTIME_MENU_MAX_HEIGHT,
        );
        let trigger_bounds_entity = cx.weak_entity();
        let tracked_content = div()
            .when(compact, |this| this.size_full())
            .when(!compact, |this| this.flex_none())
            .on_prepaint(move |bounds, _, cx| {
                let _ = trigger_bounds_entity.update(cx, |this, cx| {
                    if this.new_session_composer_geometry.runtime_trigger_bounds != Some(bounds) {
                        this.new_session_composer_geometry.runtime_trigger_bounds = Some(bounds);
                        if this.new_session_runtime_menu_open {
                            cx.notify();
                        }
                    }
                });
            })
            .child(content);
        let trigger = Button::new("new-session-runtime-model")
            .xsmall()
            .ghost()
            .h(px(32.0))
            .when(compact, |button| button.compact().w(px(32.0)))
            .when(!compact, |button| button.px_2())
            .tooltip(tooltip)
            .child(tracked_content)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    this.runtime_menu_trigger_press_was_open =
                        this.runtime_menu_closing_since.is_some();
                }),
            )
            .disabled(self.agent_action_pending || self.new_session_agent_id.is_none());
        let separator = || {
            div()
                .mx(px(2.0))
                .my_1()
                .h(px(1.0))
                .flex_none()
                .bg(cx.theme().border.opacity(0.70))
        };
        let closing = self.runtime_menu_closing_since;
        // See the current-session twin: a closed popover never paints this.
        let menu_mounted = self.new_session_runtime_menu_open || closing.is_some();
        let menu_content = match menu_view {
            _ if !menu_mounted => div().into_any_element(),
            ComposerRuntimeMenuView::AuthSource => match (catalog.as_ref(), agent_id.as_ref()) {
                (Some(catalog), Some(agent_id)) => self.render_provider_model_groups(
                    agent_id,
                    catalog,
                    selection.as_ref(),
                    preferred_model_selection.as_ref(),
                    self.new_session_runtime_search.clone(),
                    true,
                    cx,
                ),
                _ => runtime_menu_empty_state(self.runtime_provider_favorites_view, cx),
            },
            ComposerRuntimeMenuView::Authentication => {
                match (agent_id.clone(), menu_auth_source.clone()) {
                    (Some(agent_id), Some(auth_source)) => {
                        self.render_runtime_authentication_menu(agent_id, auth_source, true, cx)
                    }
                    _ => runtime_menu_empty_state(self.runtime_provider_favorites_view, cx),
                }
            }
            ComposerRuntimeMenuView::Model => {
                let auth_source_label = menu_auth_source
                    .as_ref()
                    .and_then(|auth_source| {
                        catalog
                            .as_ref()
                            .map(|catalog| runtime_auth_source_label(catalog, auth_source))
                    })
                    .unwrap_or_else(|| no_configuration.to_string());
                let agent_label = agent_id
                    .as_ref()
                    .map(|agent_id| runtime_agent_label(&self.agent_snapshots, agent_id))
                    .unwrap_or_else(|| no_configuration.to_string());
                let rows = model_choices
                    .into_iter()
                    .map(|choice| {
                        let selected = selection.as_ref().is_some_and(|selected| {
                            choice.selection.agent_id == selected.agent_id
                                && choice.selection.auth_source == selected.auth_source
                                && choice.selection.model == selected.model
                        });
                        let runtime_selection = choice.selection;
                        let icon = runtime_selection
                            .model_id()
                            .and_then(|model_id| {
                                model_brand_icon(
                                    model_id,
                                    px(16.0),
                                    Some(cx.theme().foreground.opacity(0.88)),
                                )
                            })
                            .unwrap_or_else(|| {
                                new_session_selector_icon(
                                    "icons/vibex/sparkles.svg",
                                    theme::semantic_color("chart-2", cx.theme().is_dark()),
                                )
                            });
                        let agent_label = agent_label.clone();
                        let auth_source_label = auth_source_label.clone();
                        Button::new(format!(
                            "new-session-runtime-model:{}",
                            runtime_model_selection_key(&runtime_selection.model)
                        ))
                        .small()
                        .ghost()
                        .w_full()
                        .h(px(48.0))
                        .flex_none()
                        .px_2()
                        .justify_start()
                        .selected(selected)
                        .rounded(gpui_component::button::ButtonRounded::Size(px(6.0)))
                        .child(
                            h_flex()
                                .size_full()
                                .min_w_0()
                                .gap_2()
                                .child(icon)
                                .child(
                                    v_flex()
                                        .min_w_0()
                                        .flex_1()
                                        .child(div().truncate().text_sm().child(choice.label))
                                        .child(
                                            div()
                                                .truncate()
                                                .text_xs()
                                                .text_color(cx.theme().muted_foreground)
                                                .child(format!(
                                                    "{agent_label} / {auth_source_label}"
                                                )),
                                        ),
                                )
                                .when(selected, |this| {
                                    this.child(Icon::new(IconName::Check).size(px(14.0)))
                                }),
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.choose_new_session_runtime(
                                    runtime_selection.clone(),
                                    window,
                                    cx,
                                )
                            },
                        ))
                    })
                    .collect::<Vec<_>>();
                v_flex()
                    .h_full()
                    .min_h_0()
                    .child(
                        Button::new("new-session-runtime-back-to-profile")
                            .small()
                            .ghost()
                            .w_full()
                            .h(px(32.0))
                            .flex_none()
                            .px_2()
                            .justify_start()
                            .text_color(cx.theme().muted_foreground)
                            .icon(Icon::new(IconName::ArrowLeft).size(px(14.0)))
                            .label(auth_source_label)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.navigate_new_session_runtime_menu(
                                    ComposerRuntimeMenuView::AuthSource,
                                    None,
                                    cx,
                                )
                            })),
                    )
                    .child(separator())
                    .child(
                        v_flex()
                            .min_h_0()
                            .flex_1()
                            .overflow_y_scrollbar()
                            .scroll_gutter()
                            .when(rows.is_empty(), |this| {
                                this.child(runtime_menu_empty_state(
                                    self.runtime_provider_favorites_view,
                                    cx,
                                ))
                            })
                            .children(rows),
                    )
                    .into_any_element()
            }
        };
        let menu_panel = v_flex()
            .id("new-session-runtime-cascade-content")
            .w(px(menu_width))
            .h(px(menu_placement.height))
            .min_h_0()
            .overflow_hidden()
            .rounded(px(COMPOSER_RUNTIME_CARD_RADIUS))
            .border_1()
            .border_color(theme::popover_border_color(cx.theme()))
            .bg(cx.theme().popover)
            .shadow_lg()
            .child(menu_content);

        let popover = Popover::new("new-session-runtime-cascade")
            .anchor(menu_placement.anchor)
            .appearance(false)
            // The panel stays mounted through the exit timeline; `closing`
            // holds it up while `menu_out` plays.
            .open(self.new_session_runtime_menu_open || closing.is_some())
            .on_open_change(cx.listener(|this, open, window, cx| {
                this.set_new_session_runtime_menu_open(*open, window, cx)
            }))
            .trigger(trigger)
            .child(runtime_menu_motion(
                "new-session-runtime-cascade".to_string(),
                closing,
                menu_panel,
            ))
            // 0.7.0 measures the trigger gap with `offset`; the anchor alone
            // picks the side. The legacy `top`/`bottom` inset would add to it.
            .offset(px(menu_placement.trigger_offset));
        div().flex_none().child(popover).into_any_element()
    }

    pub(in crate::app) fn render_new_session_panel(
        &mut self,
        strings: &'static Strings,
        column_width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // A chip tuning recorded by a callback that could not touch the input
        // is applied here, where a window is available. It goes through the
        // same writer the cascade uses, so there is one way to edit a token.
        if let Some((agent_id, selection)) = self.pending_new_session_chip_selection.take() {
            self.apply_delegation_chip_selection_for(
                ComposerTarget::NewSession,
                &agent_id,
                &selection,
                window,
                cx,
            );
            self.remember_runtime_selection(&selection);
        }
        // A draft that names a collaborator is tuning that collaborator, exactly
        // as the session composer does. Without this the page's controls always
        // described the Agent being started, so a chip's depth, mode or feature
        // values were unreachable from here.
        let delegation_subject = self.delegation_subject_for(ComposerTarget::NewSession, cx);
        let chip_selection = delegation_subject.as_ref().and_then(|mention| {
            self.runtime_catalog
                .as_deref()
                .and_then(|catalog| delegation_chip_selection(catalog, mention))
        });
        let selection = chip_selection
            .clone()
            .or_else(|| self.new_session_runtime_selection.clone());
        let projection = selection.as_ref().and_then(|selection| {
            self.runtime_catalog
                .as_ref()
                .map(|catalog| RuntimeCascadeProjection::from_catalog(catalog, selection))
        });
        let agent_choices = self.new_session_agent_choices();
        let agent_sort_manual_active = self
            .ui_state
            .agent_tab_order
            .iter()
            .any(|id| agent_choices.iter().any(|agent| agent.id.as_str() == id));
        let is_dark = cx.theme().is_dark();
        // Size the selector row against the remaining workbench column width so
        // opening the right rail or editor panel beside the New Session home
        // switches to compact controls instead of crowding the composer.
        let compact_runtime_controls = composer_runtime_controls_are_compact(column_width);
        let chart_3 = theme::semantic_color("chart-3", is_dark);
        let chart_4 = theme::semantic_color("chart-4", is_dark);
        let reasoning_efforts = projection
            .as_ref()
            .map(|projection| projection.reasoning_efforts.clone())
            .unwrap_or_default();
        let modes = projection
            .as_ref()
            .map(|projection| projection.modes.clone())
            .unwrap_or_default();
        let features = projection
            .as_ref()
            .map(|projection| projection.features.clone())
            .unwrap_or_default();
        let plugin_authoring = self.new_session_plugin_authoring.clone();
        let plugin_authoring_active = plugin_authoring.is_some();
        // The switch and the prompt mark agree on the Agent: the resolved
        // runtime is the page's selection, and the draft's Agent is the same
        // one while the catalog is still arriving.
        let transport_agent_id = selection
            .as_ref()
            .map(|selection| &selection.agent_id)
            .or(self.new_session_agent_id.as_ref());
        let transport_switch = plugin_authoring
            .as_ref()
            .map(|draft| self.render_new_session_plugin_authoring_badge(draft, is_dark, cx))
            .or_else(|| self.render_new_session_transport_switch(transport_agent_id, cx));
        // The mode is announced by the prompt mark, not by repainting the box:
        // changing the surface and padding moved the input line and the send
        // button every time the reader switched. A remembered terminal choice
        // that this Agent cannot run is not a terminal mode, so it earns no
        // mark.
        let terminal_transport = effective_new_session_transport(
            self.ui_state
                .session
                .remembered_new_session_transport(transport_agent_id),
            transport_agent_id,
        )
        .is_terminal();
        let terminal_transport = terminal_transport && !plugin_authoring_active;
        // The reader's configured code face, which is the one a terminal would
        // use: the prompt should not invent a second monospace.
        let prompt_font = self
            .ui_state
            .appearance
            .code_font
            .family
            .clone()
            .unwrap_or_else(|| crate::theme::default_mono_font_family().to_string());
        let runtime_controls_cascade = self.render_new_session_runtime_cascade(
            selection.clone(),
            self.runtime_catalog.clone(),
            compact_runtime_controls,
            cx,
        );
        let mut runtime_controls_other = Vec::new();
        if !reasoning_efforts.is_empty() {
            let default_effort = runtime_default_reasoning_effort(&reasoning_efforts);
            runtime_controls_other.push(self.render_new_session_runtime_choice(
                "effort".into(),
                strings.reasoning_depth.into(),
                new_session_selector_icon("icons/vibex/brain.svg", chart_3),
                reasoning_efforts,
                runtime_reasoning_effort_value(selection.as_ref()),
                default_effort,
                compact_runtime_controls,
                cx,
            ));
        }
        if !modes.is_empty() {
            runtime_controls_other.push(
                self.render_new_session_runtime_choice(
                    "mode".into(),
                    strings.conversation_mode.into(),
                    new_session_selector_icon("icons/vibex/shield-alert.svg", chart_4),
                    modes,
                    selection
                        .as_ref()
                        .and_then(|selection| selection.mode_id.clone())
                        .unwrap_or_default(),
                    None,
                    compact_runtime_controls,
                    cx,
                ),
            );
        }
        if let Some(selection) = selection.as_ref() {
            for feature in features {
                runtime_controls_other.push(self.render_runtime_feature(
                    RuntimeFeatureTarget::NewSession,
                    feature,
                    selection.clone(),
                    compact_runtime_controls,
                    cx,
                ));
            }
        }
        let selected_agent_id = self.new_session_agent_id.clone();
        let selected_agent_tab = selected_agent_id.as_ref().and_then(|selected_id| {
            agent_choices
                .iter()
                .position(|agent| &agent.id == selected_id)
                .map(|index| (selected_id.clone(), index))
        });
        reveal_new_session_agent_tab(
            &mut self.new_session_agent_tabs_revealed,
            &self.new_session_agent_tabs_scroll,
            selected_agent_tab,
            cx.has_active_drag(),
        );
        let has_agent_choices = !agent_choices.is_empty();
        let agents_loading = agent_choices.is_empty()
            && ((!self.sessions_loaded && self.agent_error.is_none())
                || self.runtime_switch_pending.is_some()
                || self.agent_catalog_retry_pending);
        let creation_pending = self.pending_new_session.is_some();
        let card_color = theme::semantic_color("card", is_dark);
        let muted_color = theme::semantic_color("muted", is_dark);
        let muted_foreground = theme::semantic_color("muted-foreground", is_dark);
        let popover_color = theme::semantic_color("popover", is_dark);
        let popover_foreground = theme::semantic_color("popover-foreground", is_dark);
        let border_color = theme::semantic_color("border", is_dark);
        let input_color = theme::semantic_color("input", is_dark);
        let agent_tabs = if agents_loading {
            vec![
                h_flex()
                    .id("new-session-agents-loading")
                    .h(px(36.0))
                    .px_3()
                    .gap_2()
                    .items_center()
                    .rounded(px(18.0))
                    .text_xs()
                    .text_color(muted_foreground)
                    .child(
                        ActivityIndicator::sidebar("new-session-agents-loading-indicator")
                            .size(px(NEW_SESSION_AGENT_CHIP_MARK_SIZE))
                            .color(muted_foreground),
                    )
                    .child(strings.loading_runtime)
                    .into_any_element(),
            ]
        } else if agent_choices.is_empty() {
            vec![
                Button::new("new-session-add-agent")
                    .small()
                    .secondary()
                    .h(px(36.0))
                    .px_3()
                    .rounded(px(18.0))
                    .icon(IconName::Plus)
                    .label(strings.new_session_add_agent)
                    .on_click(
                        cx.listener(|this, _, _, cx| this.open_management_and_discover_agents(cx)),
                    )
                    .into_any_element(),
            ]
        } else {
            agent_choices
                .into_iter()
                .map(|agent| {
                    let brand_identity = agent_brand_identity(&agent);
                    let active = selected_agent_id.as_ref() == Some(&agent.id);
                    let downloading = is_new_session_agent_downloading(&agent);
                    let agent_id = agent.id;
                    let agent_id_string = agent_id.as_str().to_string();
                    let agent_label = agent.label;
                    // The brand mark says which Agent this is; the pulse says
                    // it is not ready yet. Both occupy the same 16 px square,
                    // so the label beside them does not move when the download
                    // lands and the pulse turns back into the logo.
                    let icon = if downloading {
                        ActivityIndicator::sidebar(format!(
                            "new-session-agent-download-{agent_id_string}"
                        ))
                        .size(px(NEW_SESSION_AGENT_CHIP_MARK_SIZE))
                        // The session rows walk this mark green when the
                        // Agent keeps working by itself. A download does the
                        // same: it needs no further press from the reader, so
                        // it wears the color that says "still going on its
                        // own" rather than the neutral working mark.
                        .color(cx.theme().success)
                        .into_any_element()
                    } else {
                        runtime_agent_icon(&brand_identity)
                    };
                    let active_drop_after =
                        self.new_session_agent_drop_target
                            .as_ref()
                            .and_then(|target| {
                                (cx.has_active_drag() && target.agent_id == agent_id_string)
                                    .then_some(target.after)
                            });
                    let button = button_with_aria_label(
                        Button::new(format!("new-session-agent-{agent_id_string}"))
                            .small()
                            .ghost()
                            .h(px(36.0))
                            .px_3()
                            .rounded(px(18.0))
                            .child(icon)
                            .child(agent_label.clone())
                            .when(downloading, |this| {
                                this.tooltip(locale::text(
                                    "Downloading. Follow the progress in Config Center.",
                                    "正在下载。请进入配置中心查看进度。",
                                    "正在下載。請進入配置中心查看進度。",
                                ))
                            })
                            .text_color(if active {
                                cx.theme().foreground
                            } else {
                                cx.theme().muted_foreground
                            })
                            .when(active, |this| {
                                this.border_1()
                                    .border_color(cx.theme().border.opacity(0.60))
                                    .bg(cx.theme().background)
                                    .shadow_xs()
                            })
                            .disabled(self.agent_action_pending)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.choose_new_session_agent(agent_id.clone(), window, cx)
                            })),
                        if downloading {
                            SharedString::from(format!(
                                "{}, {}",
                                agent_label,
                                locale::text("downloading", "正在下载", "正在下載")
                            ))
                        } else {
                            SharedString::from(agent_label.clone())
                        },
                    );
                    let drag_payload = NewSessionAgentDrag {
                        agent_id: agent_id_string.clone(),
                        label: agent_label.into(),
                        brand_identity,
                    };
                    let drag_entity = cx.weak_entity();
                    let drag_target_agent_id = agent_id_string.clone();
                    div()
                        .id(format!("new-session-agent-drag-{agent_id_string}"))
                        .relative()
                        .flex_none()
                        .when_some(active_drop_after, |this, after| {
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
                        .on_drag(drag_payload, move |drag, _, _, cx| {
                            cx.stop_propagation();
                            let _ = drag_entity.update(cx, |this, cx| {
                                this.new_session_agent_drop_target = None;
                                cx.notify();
                            });
                            cx.new(|_| drag.clone())
                        })
                        .on_drag_move(cx.listener(
                            move |this, event: &DragMoveEvent<NewSessionAgentDrag>, _, cx| {
                                let moving_agent_id = event.drag(cx).agent_id.clone();
                                let position = event.event.position;
                                let inside_expanded_target = position.x
                                    >= event.bounds.left()
                                        - px(NEW_SESSION_AGENT_DRAG_HORIZONTAL_SLOP)
                                    && position.x
                                        <= event.bounds.right()
                                            + px(NEW_SESSION_AGENT_DRAG_HORIZONTAL_SLOP)
                                    && position.y
                                        >= event.bounds.top()
                                            - px(NEW_SESSION_AGENT_DRAG_VERTICAL_SLOP)
                                    && position.y
                                        <= event.bounds.bottom()
                                            + px(NEW_SESSION_AGENT_DRAG_VERTICAL_SLOP);
                                if !inside_expanded_target
                                    || moving_agent_id == drag_target_agent_id
                                {
                                    return;
                                }

                                let next = NewSessionAgentDropTarget {
                                    agent_id: drag_target_agent_id.clone(),
                                    after: position.x >= event.bounds.center().x,
                                };
                                if this.new_session_agent_drop_target.as_ref() == Some(&next) {
                                    return;
                                }

                                cx.stop_propagation();
                                this.new_session_agent_drop_target = Some(next.clone());
                                this.move_new_session_agent_order_relative(
                                    &moving_agent_id,
                                    &next.agent_id,
                                    next.after,
                                    cx,
                                );
                            },
                        ))
                        .on_drop(cx.listener(move |this, _: &NewSessionAgentDrag, _, cx| {
                            this.new_session_agent_drop_target = None;
                            cx.notify();
                        }))
                        .child(button)
                        .into_any_element()
                })
                .collect::<Vec<_>>()
        };

        let agent_sort_entity = cx.weak_entity();
        let agent_sort_strategy = self.ui_state.agent_sort_strategy;
        let alphabetical_entity = agent_sort_entity.clone();
        let frequency_entity = agent_sort_entity;
        let agent_sort_control = Button::new("new-session-agent-sort")
            .xsmall()
            .ghost()
            .compact()
            .size(px(28.0))
            .flex_none()
            .tooltip(locale::text("Sort agents", "Agent 排序", "Agent 排序"))
            .icon(IconName::SortAscending)
            .disabled(self.agent_action_pending)
            .dropdown_menu(move |menu, _, _| {
                let alphabetical_entity = alphabetical_entity.clone();
                let frequency_entity = frequency_entity.clone();
                menu.item(
                    PopupMenuItem::new(locale::text("Sort by name", "按名称排序", "按名稱排序"))
                        .icon(sidebar_icon("icons/vibex/list-checks.svg"))
                        .checked(
                            !agent_sort_manual_active
                                && agent_sort_strategy == AgentSortStrategy::Alphabetical,
                        )
                        .on_click(move |_, _, cx| {
                            let _ = alphabetical_entity.update(cx, |this, cx| {
                                this.set_agent_sort_strategy(AgentSortStrategy::Alphabetical, cx)
                            });
                        }),
                )
                .item(
                    PopupMenuItem::new(locale::text(
                        "Sort by usage",
                        "按使用频率排序",
                        "按使用頻率排序",
                    ))
                    .icon(sidebar_icon("icons/vibex/activity.svg"))
                    .checked(
                        !agent_sort_manual_active
                            && agent_sort_strategy == AgentSortStrategy::UsageFrequency,
                    )
                    .on_click(move |_, _, cx| {
                        let _ = frequency_entity.update(cx, |this, cx| {
                            this.set_agent_sort_strategy(AgentSortStrategy::UsageFrequency, cx)
                        });
                    }),
                )
                .separator()
                .item(
                    PopupMenuItem::new(locale::text(
                        "Custom order (drag to adjust)",
                        "自定义排序（拖动调整）",
                        "自訂排序（拖動調整）",
                    ))
                    .icon(sidebar_icon("icons/vibex/grip-vertical.svg"))
                    .checked(agent_sort_manual_active)
                    .disabled(true),
                )
            })
            .anchor(Anchor::TopRight);

        let active_project_id = self.new_session_workspace.project_id.clone();
        // The authority that runs the Agent hands out the root a project-less
        // session runs in, so a backend that cannot resolve one leaves the
        // temporary row disabled and says why.
        let workspace_button = self.render_new_session_project_menu(
            active_project_id.as_ref(),
            strings,
            border_color,
            muted_color,
            muted_foreground,
            popover_color,
            popover_foreground,
            cx,
        );
        let can_create_worktree = self.backend.as_ref().is_some_and(|backend| {
            backend
                .capabilities()
                .git
                .supports(BackendOperation::GitWorktreeCreate)
        });
        let fixed_workspace_id = self
            .new_session_workspace
            .fixed_workspace
            .as_ref()
            .map(|workspace| workspace.id.clone());
        let worktree_selected = self.new_session_workspace.location
            == NewSessionLocation::NewWorktree
            && fixed_workspace_id.is_none();
        let worktree_ready = can_create_worktree && self.new_session_workspace.worktree_available();
        let git_worktree_options_visible = worktree_ready;
        let new_worktree_label = locale::text("New Worktree", "新建 Worktree", "新增 Worktree");
        let local_location_label = locale::text("Local", "本地", "本機").to_string();
        let active_project_workspaces = active_project_id
            .as_ref()
            .map(|project_id| {
                self.workspaces
                    .iter()
                    .filter(|(project, _)| project.id == *project_id)
                    .map(|(_, workspace)| workspace.clone())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let has_managed_workspaces = active_project_workspaces
            .iter()
            .any(|workspace| workspace.mode == WorkspaceMode::VibexWorktree);
        let show_location_control = git_worktree_options_visible || has_managed_workspaces;
        let selected_workspace_id = fixed_workspace_id.clone().or_else(|| {
            (self.new_session_workspace.location == NewSessionLocation::CurrentCheckout)
                .then(|| self.new_session_workspace.origin_workspace_id.clone())
                .flatten()
        });
        let mut workspace_options = active_project_workspaces
            .into_iter()
            .filter(|workspace| {
                workspace.mode == WorkspaceMode::VibexWorktree || git_worktree_options_visible
            })
            .map(|workspace| {
                let workspace_id = workspace.id.as_str().to_string();
                let label = if workspace.mode == WorkspaceMode::CurrentCheckout {
                    local_location_label.clone()
                } else {
                    self.ui_state
                        .sidebar
                        .worktree_titles
                        .get(&workspace_id)
                        .cloned()
                        .or_else(|| {
                            self.workspace_contexts
                                .get(&workspace_id)
                                .and_then(|context| context.branch.as_deref())
                                .map(sidebar_workspace_branch_name)
                                .map(str::to_string)
                        })
                        .or_else(|| {
                            Path::new(&workspace.root_path)
                                .file_name()
                                .and_then(|name| name.to_str())
                                .filter(|name| !name.is_empty())
                                .map(str::to_string)
                        })
                        .unwrap_or_else(|| workspace.root_path.clone())
                };
                (workspace, workspace_id, label)
            })
            .collect::<Vec<_>>();
        workspace_options.sort_by_key(|(workspace, _, label)| {
            (
                workspace.mode != WorkspaceMode::CurrentCheckout,
                label.to_lowercase(),
            )
        });
        let worktree_reason = new_session_worktree_unavailable_reason(
            self.resolved_locale(),
            &self.new_session_workspace,
            self.new_session_eligibility_error.as_deref(),
            can_create_worktree,
        );

        let base_ref_options = self
            .new_session_workspace
            .eligibility
            .as_ref()
            .map(|eligibility| eligibility.selectable_base_refs.clone())
            .unwrap_or_default();
        // The kit `Select` owns the menu, its search field, and the arrow/enter
        // navigation, so the choices only have to be reloaded when Git reports a
        // different set of base branches.
        if self.new_session_base_ref_choices != base_ref_options {
            self.new_session_base_ref_choices = base_ref_options.clone();
            let choices = base_ref_options
                .iter()
                .map(|name| NewSessionBaseRefChoice { name: name.clone() })
                .collect::<Vec<_>>();
            let selected = self.new_session_workspace.base_ref.clone();
            self.new_session_base_ref_select.update(cx, |select, cx| {
                select.set_items(choices, window, cx);
                match selected.as_ref() {
                    Some(selected) => select.set_selected_value(selected, window, cx),
                    None => select.set_selected_index(None, window, cx),
                }
            });
        }
        let folder_control = self.render_new_session_folder_control(
            border_color,
            muted_foreground,
            popover_color,
            popover_foreground,
            window,
            cx,
        );
        let base_ref_button = div()
            .flex_none()
            .max_w(px(208.0))
            .child(
                Select::new(&self.new_session_base_ref_select)
                    .id("new-session-base-ref")
                    .small()
                    .h(px(32.0))
                    .text_xs()
                    .icon(Icon::default().path("icons/vibex/git-branch.svg"))
                    .menu_width(px(282.0))
                    .menu_max_h(px(240.0))
                    .placeholder(locale::text("Select base", "选择基线", "選擇基線"))
                    .search_placeholder(locale::text("Search branches", "搜索分支", "搜尋分支"))
                    .empty(|_, _| {
                        div()
                            .px_2()
                            .py_3()
                            .text_xs()
                            .child(locale::text("No branches", "没有匹配分支", "沒有符合分支"))
                            .into_any_element()
                    })
                    .disabled(self.agent_action_pending || base_ref_options.is_empty()),
            )
            .into_any_element();

        let (settings_panel, settings_panel_width, custom_path_invalid, worktree_name_invalid) =
            self.render_new_session_worktree_settings_panel(
                active_project_id.as_ref(),
                worktree_ready,
                input_color,
                muted_foreground,
                popover_foreground,
                window,
                cx,
            );
        let workspace_rows =
            workspace_options
                .iter()
                .map(|(workspace, workspace_id, workspace_label)| {
                    let selected = selected_workspace_id
                        .as_ref()
                        .is_some_and(|id| id.as_str() == workspace_id);
                    let workspace_id_for_click = workspace.id.clone();
                    let icon = if workspace.mode == WorkspaceMode::VibexWorktree {
                        sidebar_icon("icons/vibex/git-branch.svg")
                            .size(px(14.0))
                            .into_any_element()
                    } else {
                        Icon::new(IconName::Folder)
                            .size(px(14.0))
                            .into_any_element()
                    };
                    Button::new(format!("new-session-workspace-{workspace_id}"))
                        .small()
                        .ghost()
                        .w_full()
                        .h(px(32.0))
                        .px_2()
                        .selected(selected)
                        .rounded(gpui_component::button::ButtonRounded::Size(px(7.0)))
                        .text_color(popover_foreground)
                        .child(
                            h_flex()
                                .w_full()
                                .justify_between()
                                .gap_2()
                                .child(h_flex().min_w_0().gap_2().child(icon).child(
                                    div().min_w_0().truncate().child(workspace_label.clone()),
                                ))
                                .when(selected, |this| {
                                    this.child(Icon::new(IconName::Check).size(px(14.0)))
                                }),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.select_new_session_target(
                                NewSessionOpenTarget::Workspace(workspace_id_for_click.clone()),
                                window,
                                cx,
                            );
                            this.new_session_workspace_mode_menu_open = false;
                            this.new_session_input
                                .update(cx, |input, cx| input.focus(window, cx));
                        }))
                        .into_any_element()
                })
                .collect::<Vec<_>>();
        let new_worktree_button = Button::new("new-session-location-worktree")
            .small()
            .ghost()
            .w_full()
            .h(px(32.0))
            .px_2()
            .selected(worktree_selected)
            .rounded(gpui_component::button::ButtonRounded::Size(px(7.0)))
            .text_color(popover_foreground)
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .gap_2()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(sidebar_icon("icons/vibex/git-branch.svg").size(px(14.0)))
                            .child(new_worktree_label),
                    )
                    .when(worktree_selected, |this| {
                        this.child(Icon::new(IconName::Check).size(px(14.0)))
                    }),
            )
            .tooltip(worktree_reason.clone().unwrap_or_else(|| {
                locale::text(
                    "Create an isolated Git Worktree",
                    "创建隔离的 Git Worktree",
                    "建立隔離的 Git Worktree",
                )
                .to_string()
            }))
            .disabled(self.agent_action_pending || !worktree_ready)
            .on_click(cx.listener(|this, _, window, cx| {
                this.select_new_session_worktree(window, cx);
                this.new_session_workspace_mode_menu_open = false;
                this.new_session_input
                    .update(cx, |input, cx| input.focus(window, cx));
            }));
        let mode_panel = v_flex()
            .w(px(settings_panel_width))
            .min_w_0()
            .max_h(window.viewport_size().height - px(16.0))
            .overflow_y_scrollbar()
            .rounded(px(8.0))
            .border_1()
            .border_color(border_color)
            .bg(popover_color)
            .p_2()
            .scroll_gutter()
            .text_color(popover_foreground)
            .shadow_lg()
            .children(workspace_rows)
            .when(git_worktree_options_visible, |this| {
                this.child(
                    div()
                        .mx(px(-2.0))
                        .my_1()
                        .h(px(1.0))
                        .bg(border_color.opacity(0.60)),
                )
                .child(new_worktree_button)
            })
            .when(worktree_selected, |this| {
                this.child(
                    div()
                        .mx(px(-2.0))
                        .mt_2()
                        .h(px(1.0))
                        .bg(border_color.opacity(0.60)),
                )
                .child(settings_panel)
            });
        let selected_workspace_mode = selected_workspace_id.as_ref().and_then(|id| {
            workspace_options
                .iter()
                .find(|(_, workspace_id, _)| id.as_str() == workspace_id)
                .map(|(workspace, _, _)| workspace.mode)
        });
        let mode_trigger_icon =
            if worktree_selected || selected_workspace_mode == Some(WorkspaceMode::VibexWorktree) {
                sidebar_icon("icons/vibex/git-branch.svg")
                    .size(px(14.0))
                    .text_color(muted_foreground)
                    .into_any_element()
            } else {
                Icon::new(IconName::Folder)
                    .size(px(14.0))
                    .text_color(muted_foreground)
                    .into_any_element()
            };
        let mode_trigger_label = if worktree_selected {
            new_worktree_label.to_string()
        } else if let Some(selected_workspace_id) = selected_workspace_id.as_ref() {
            workspace_options
                .iter()
                .find(|(_, workspace_id, _)| selected_workspace_id.as_str() == workspace_id)
                .map(|(_, _, label)| label.clone())
                .unwrap_or(local_location_label.clone())
        } else {
            local_location_label.clone()
        };
        let mode_trigger = Button::new("new-session-workspace-mode")
            .xsmall()
            .ghost()
            .h(px(32.0))
            .px_2()
            .selected(self.new_session_workspace_mode_menu_open)
            .text_color(muted_foreground)
            .child(
                h_flex()
                    .gap(px(6.0))
                    .child(mode_trigger_icon)
                    .child(mode_trigger_label)
                    .child(Icon::new(IconName::ChevronDown).size(px(13.0))),
            )
            .disabled(self.agent_action_pending);
        let location_control = Popover::new("new-session-workspace-mode-menu")
            .appearance(false)
            .anchor(Anchor::TopLeft)
            .open(self.new_session_workspace_mode_menu_open)
            .on_open_change(cx.listener(|this, open, _, cx| {
                this.new_session_workspace_mode_menu_open = *open;
                cx.notify();
            }))
            .trigger(mode_trigger)
            .child(mode_panel)
            .into_any_element();
        let instance_control = self.render_new_session_instance_control(
            border_color,
            muted_color,
            muted_foreground,
            popover_color,
            popover_foreground,
            window,
            cx,
        );
        let plugin_target_dir_control = plugin_authoring.as_ref().map(|draft| {
            let short_label = short_plugin_target_dir_label(&draft.target_dir_display);
            let tooltip = if draft.reuse_existing_dir {
                locale::text_filled(
                    "Continue developing in {path} (click to edit plugin settings)",
                    "继续在 {path} 中开发插件（点击调整插件配置）",
                    "繼續在 {path} 中開發外掛（點擊調整外掛設定）",
                    &[("path", draft.target_dir_display.clone())],
                )
            } else {
                locale::text_filled(
                    "Plugin will be created in {path} when sent (click to edit plugin settings)",
                    "发送后将在 {path} 创建插件工程（点击调整插件配置）",
                    "送出後將在 {path} 建立外掛專案（點擊調整外掛設定）",
                    &[("path", draft.target_dir_display.clone())],
                )
            };
            Button::new("new-session-plugin-target-dir")
                .small()
                .ghost()
                .h(px(32.0))
                .px(px(6.0))
                .rounded(gpui_component::button::ButtonRounded::Size(px(8.0)))
                .tooltip(tooltip)
                .text_color(cx.theme().foreground)
                .child(
                    h_flex()
                        .h_full()
                        .min_w_0()
                        .items_center()
                        .gap(px(6.0))
                        .text_xs()
                        .font_medium()
                        .child(
                            Icon::new(IconName::Folder)
                                .size(px(15.0))
                                .text_color(cx.theme().primary),
                        )
                        .child(
                            div()
                                .max_w(px(220.0))
                                .min_w_0()
                                .truncate()
                                .child(short_label),
                        ),
                )
                .disabled(self.agent_action_pending)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.reopen_plugin_authoring_config(cx);
                }))
                .into_any_element()
        });
        let workspace_controls = v_flex().w_full().min_w_0().mt_2().gap(px(6.0)).child(
            h_flex()
                .w_full()
                .min_w_0()
                .flex_wrap()
                .items_center()
                .justify_start()
                .gap_2()
                .px_2()
                .when_some(instance_control, |this, instance_control| {
                    this.child(div().flex_none().child(instance_control))
                })
                .when_some(plugin_target_dir_control, |this, dir_control| {
                    this.child(div().flex_none().child(dir_control))
                })
                .when(!plugin_authoring_active, |this| {
                    this.child(div().flex_none().child(workspace_button))
                        .when(show_location_control, |this| {
                            this.child(div().flex_none().child(location_control))
                        })
                        // The filing target sits beside the project and location
                        // triggers, not at the far end of the row: all three answer
                        // "where does this session go", and the row reads left to right
                        // from the project down to the folder inside it. A project with
                        // no folders offers nothing, so the row simply moves on to the
                        // next control.
                        .when_some(folder_control, |this, folder_control| {
                            this.child(div().flex_none().child(folder_control))
                        })
                        .when(worktree_selected, |this| {
                            this.child(div().flex_none().child(base_ref_button))
                        })
                })
                .when(has_agent_choices, |this| {
                    // The two built-in panels sit with the workspace and
                    // location menus: they all answer "where and how this
                    // session runs", which keeps the prompt area for the task.
                    this.child(
                        h_flex()
                            .flex_none()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .h(px(12.0))
                                    .w(px(1.0))
                                    .bg(cx.theme().border.opacity(0.60)),
                            )
                            .child(self.render_new_session_tool_toggles(cx)),
                    )
                })
                // Pushed to the far end: the transport is a property of the
                // session this page will create, not another "where does it
                // run" control, so it sits opposite the workspace row rather
                // than inside the prompt box. An Agent with only the interface
                // mode draws no switch, so the spacer simply has nothing to
                // push.
                .child(div().flex_1())
                .when_some(transport_switch, |this, transport_switch| {
                    this.child(div().flex_none().child(transport_switch))
                }),
        );

        let worktree_form_valid = plugin_authoring_active
            || !worktree_selected
            || (worktree_ready
                && self.new_session_workspace.base_ref.is_some()
                && !worktree_name_invalid
                && !custom_path_invalid);
        // A downloading Agent has no runtime selection yet, which would leave
        // its create button dead: the press is the only way to hear that the
        // Agent is still arriving, so the button stays live and the submit
        // path answers with the download hint.
        let selected_agent_snapshot = self
            .new_session_agent_id
            .as_ref()
            .and_then(|agent_id| self.agent_snapshot(agent_id));
        let selected_agent_downloading = selected_agent_snapshot
            .as_ref()
            .is_some_and(is_new_session_agent_downloading);
        let selected_agent_terminal_ready = terminal_transport
            && selected_agent_snapshot.as_ref().is_some_and(|agent| {
                is_new_session_agent_available(agent)
                    && vibex_core::terminal_session_support(&agent.id).is_supported()
            });
        let selected_agent_missing_runtime = selected_agent_snapshot
            .as_ref()
            .is_some_and(is_new_session_agent_missing_managed_runtime);
        let can_create = matches!(self.runtime_status, RuntimeStatus::Ready)
            && has_agent_choices
            && (self.new_session_runtime_selection.is_some()
                || selected_agent_downloading
                || selected_agent_terminal_ready
                || selected_agent_missing_runtime)
            && worktree_form_valid
            && self.new_session_draft_has_content(cx)
            && !self.agent_action_pending
            && !creation_pending;
        let new_session_slogan = new_session_slogan_line(self, cx);
        let new_session_rephrase_undo =
            self.render_new_session_rephrase_undo(!creation_pending, cx);
        let input_geometry_entity = cx.weak_entity();
        let surface_geometry_entity = cx.weak_entity();
        let content = v_flex()
                    .w_full()
                    .max_w(px(768.0))
                    .min_w_0()
                    .min_h_0()
                    .flex_1()
                    .justify_center()
                    .gap_5()
                    .child(
                        v_flex()
                            .id("new-session-intro")
                            // The guardian roams behind this copy and the copy
                            // itself does nothing, so the band stays transparent
                            // to the pointer. An occluding band here covered a
                            // wide part of the guardian's travel and made the
                            // entry feel unreachable; the Agent mark inside the
                            // sentence keeps its own hit target.
                            .w_full()
                            .min_w_0()
                            .items_center()
                            .text_center()
                            .child(
                                v_flex()
                                    .items_center()
                                    .text_center()
                                    .child(startup_loading_wordmark(false, cx))
                                    // The sentence sets its own type: the words
                                    // and the mark inside them are one line at
                                    // one size, so the wrapper only places it.
                                    .child(div().mt_3().child(new_session_slogan))
                                    // The sentence's line is taller than its
                                    // type — the Agent's mark stands in it — so
                                    // it takes the next step up rather than the
                                    // 4 px that would read as the description
                                    // crowding the mark's baseline.
                                    .child(
                                        div()
                                            .mt_3()
                                            .max_w(px(560.0))
                                            .text_sm()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(strings.new_session_description),
                                    ),
                            )
                    )
                    .child(
                        v_flex()
                            .id("new-session-compose")
                            .occlude()
                            .w_full()
                            .min_w_0()
                            .flex_none()
                            .when(self.new_session_expanded, |this| {
                                this.flex_1().min_h_0()
                            })
                            .gap_3()
                            .child(
                                h_flex()
                                    .w_full()
                                    .h(px(49.0))
                                    .flex_none()
                                    .min_w_0()
                                    .items_center()
                                    .gap_1()
                                    .rounded(px(28.0))
                                    .border_1()
                                    .border_color(cx.theme().border.opacity(0.60))
                                    .bg(muted_color.opacity(0.70))
                                    .p(px(6.0))
                                    .child(
                                        h_flex()
                                            .id("new-session-agent-tabs")
                                            .flex_1()
                                            .min_w_0()
                                            .h_full()
                                            .gap_1()
                                            .overflow_x_scroll()
                                            .track_scroll(&self.new_session_agent_tabs_scroll)
                                            .children(agent_tabs),
                                    )
                                    .when(has_agent_choices, |this| {
                                        this.child(agent_sort_control)
                                    }),
                            )
                            .when_some(new_session_rephrase_undo, |this, undo| {
                                this.child(
                                    div()
                                        .w_full()
                                        .min_w_0()
                                        .px(px(COMPOSER_QUEUE_HORIZONTAL_INSET))
                                        .child(undo),
                                )
                            })
                            .child(
                                v_flex()
                                    .relative()
                                    .w_full()
                                    .min_w_0()
                                    .when(self.new_session_expanded, |this| {
                                        this.flex_1().min_h(px(240.0))
                                    })
                                    .child(
                                        v_flex()
                                            .w_full()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .when(self.new_session_expanded, |this| {
                                                this.flex_1().min_h(px(240.0))
                                            })
                                            // The prompt box wears the transport it
                                            // will create, and keeps one silhouette
                                            // while doing it: the corner radius is the
                                            // page's, not the mode's, so switching
                                            // modes changes what the box *is* without
                                            // making the layout jump.
                                            .rounded(px(20.0))
                                            // One appearance for both modes. The mode
                                            // is announced by the prompt mark inside the
                                            // box, not by repainting it: a box that
                                            // changes surface, border and padding moved
                                            // the input line whenever the reader switched.
                                            .border_color(if plugin_authoring_active {
                                                cx.theme()
                                                    .primary
                                                    .opacity(if is_dark { 0.72 } else { 0.62 })
                                            } else {
                                                crate::plugin_theme_visuals::composer_border_override(
                                                    cx.theme().is_dark(),
                                                    false,
                                                    cx.theme().border.opacity(0.72),
                                                )
                                            })
                                            .bg(card_color)
                                            .border_1()
                                            .map(|this| {
                                                if plugin_authoring_active {
                                                    this.shadow(vec![
                                                        gpui::BoxShadow::new(
                                                            px(0.0),
                                                            px(0.0),
                                                            cx.theme().primary.opacity(if is_dark {
                                                                0.18
                                                            } else {
                                                                0.12
                                                            }),
                                                        )
                                                        .blur_radius(px(16.0))
                                                        .spread_radius(px(1.0)),
                                                        gpui::BoxShadow::new(
                                                            px(0.0),
                                                            px(8.0),
                                                            gpui::hsla(0.0, 0.0, 0.0, 0.16),
                                                        )
                                                        .blur_radius(px(20.0))
                                                        .spread_radius(px(-4.0)),
                                                    ])
                                                } else if let Some(glow) =
                                                    crate::plugin_theme_visuals::composer_glow_shadows(
                                                        cx.theme().is_dark(),
                                                        false,
                                                    )
                                                {
                                                    this.shadow(glow)
                                                } else {
                                                    this.shadow_lg()
                                                }
                                            })
                                    .on_prepaint(move |bounds, _, cx| {
                                        let _ = surface_geometry_entity.update(cx, |this, cx| {
                                            if this.new_session_composer_geometry.surface_bounds
                                                != Some(bounds)
                                            {
                                                this.new_session_composer_geometry.surface_bounds =
                                                    Some(bounds);
                                                cx.notify();
                                            }
                                        });
                                    })
                                    .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                                        this.add_composer_paths(paths, window, cx)
                                    }))
                                    .child(
                                        h_flex()
                                            .min_h(px(132.0))
                                            .min_w_0()
                                            .items_start()
                                            .when(self.new_session_expanded, |this| this.flex_1())
                                            .gap_2()
                                            .p_4()
                                            .pb_2()
                                            // The mark is a sibling of the input, laid
                                            // out by the same row: both start at the
                                            // top, so the mark sits on the first text
                                            // line without any absolute maths. The row
                                            // already has a minimum height, so a
                                            // one-line mark cannot change its size.
                                            .when(terminal_transport, |this| {
                                                // No fixed height: the mark is a
                                                // single line of text, and the row
                                                // already aligns every child to its
                                                // top, so its own line box is what
                                                // puts it level with the first line
                                                // of the prompt.
                                                this.child(
                                                    // Pushed down to sit on the
                                                    // placeholder's line rather
                                                    // than the row's top edge: the
                                                    // glyph's own box is shorter
                                                    // than the text line, so it
                                                    // reads high without the nudge.
                                                    div()
                                                        .flex_none()
                                                        .pt(px(6.0))
                                                        .text_size(px(14.0))
                                                        .line_height(px(21.0))
                                                        .font_weight(gpui::FontWeight::BOLD)
                                                        .font_family(prompt_font.clone())
                                                        .text_color(cx.theme().foreground)
                                                        .child("❯"),
                                                )
                                            })
                                            .child(
                                                div()
                                                    .relative()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .h_full()
                                                    .when(
                                                        self.new_session_expanded,
                                                        |this| this.self_stretch(),
                                                    )
                                                    .on_prepaint(move |bounds, _, cx| {
                                                        let _ = input_geometry_entity.update(
                                                            cx,
                                                            |this, cx| {
                                                                if this
                                                                    .new_session_composer_geometry
                                                                    .input_bounds
                                                                    != Some(bounds)
                                                                {
                                                                    this.new_session_composer_geometry
                                                                        .input_bounds = Some(bounds);
                                                                    cx.notify();
                                                                }
                                                            },
                                                        );
                                                    })
                                                    .on_key_up(cx.listener(|this, _, _window, cx| {
                                                        // Moving the caret into a
                                                        // token only keeps an open
                                                        // popup in step; opening one
                                                        // is reserved for typing.
                                                        this.refresh_active_suggestions(
                                                            ComposerTarget::NewSession,
                                                            cx,
                                                        )
                                                    }))
                                                    .on_mouse_up(
                                                        MouseButton::Left,
                                                        cx.listener(|this, _, _, cx| {
                                                            this.refresh_active_suggestions(
                                                                ComposerTarget::NewSession,
                                                                cx,
                                                            )
                                                        }),
                                                    )
                                                    .capture_action(cx.listener(
                                                        |this, _: &InputBackspace, window, cx| {
                                                            this.capture_inline_attachment_edit(
                                                                InlineAttachmentEdit::Backspace,
                                                                true,
                                                                window,
                                                                cx,
                                                            )
                                                        },
                                                    ))
                                                    .capture_action(cx.listener(
                                                        |this, _: &InputDelete, window, cx| {
                                                            this.capture_inline_attachment_edit(
                                                                InlineAttachmentEdit::Delete,
                                                                true,
                                                                window,
                                                                cx,
                                                            )
                                                        },
                                                    ))
                                                    .capture_action(cx.listener(
                                                        |this, _: &InputMoveLeft, window, cx| {
                                                            if this.capture_composer_suggestion_tab(
                                                                ComposerTarget::NewSession,
                                                                false,
                                                                cx,
                                                            ) {
                                                                cx.stop_propagation();
                                                                return;
                                                            }
                                                            this.capture_inline_attachment_edit(
                                                                InlineAttachmentEdit::Left,
                                                                true,
                                                                window,
                                                                cx,
                                                            )
                                                        },
                                                    ))
                                                    .capture_action(cx.listener(
                                                        |this, _: &InputMoveRight, window, cx| {
                                                            if this.capture_composer_suggestion_tab(
                                                                ComposerTarget::NewSession,
                                                                true,
                                                                cx,
                                                            ) {
                                                                cx.stop_propagation();
                                                                return;
                                                            }
                                                            this.capture_inline_attachment_edit(
                                                                InlineAttachmentEdit::Right,
                                                                true,
                                                                window,
                                                                cx,
                                                            )
                                                        },
                                                    ))
                                                    .capture_action(cx.listener(
                                                        |this, _: &InputCopy, window, cx| {
                                                            this.capture_composer_copy(true, window, cx)
                                                        },
                                                    ))
                                                    .capture_action(cx.listener(
                                                        |this, _: &InputPaste, window, cx| {
                                                            this.capture_composer_paste(true, window, cx)
                                                        },
                                                    ))
                                                    .capture_action(cx.listener(
                                                        |this, _: &InputMoveUp, window, cx| {
                                                            this.capture_composer_suggestion_action(
                                                                ComposerTarget::NewSession,
                                                                ComposerSuggestionAction::Previous,
                                                                window,
                                                                cx,
                                                            )
                                                        },
                                                    ))
                                                    .capture_action(cx.listener(
                                                        |this, _: &InputMoveDown, window, cx| {
                                                            this.capture_composer_suggestion_action(
                                                                ComposerTarget::NewSession,
                                                                ComposerSuggestionAction::Next,
                                                                window,
                                                                cx,
                                                            )
                                                        },
                                                    ))
                                                    .capture_action(cx.listener(
                                                        |this, _: &InputIndentInline, window, cx| {
                                                            this.capture_composer_suggestion_action(
                                                                ComposerTarget::NewSession,
                                                                ComposerSuggestionAction::Apply,
                                                                window,
                                                                cx,
                                                            )
                                                        },
                                                    ))
                                                    .capture_action(cx.listener(
                                                        |this, _: &InputEnter, window, cx| {
                                                            this.capture_composer_suggestion_action(
                                                                ComposerTarget::NewSession,
                                                                ComposerSuggestionAction::Apply,
                                                                window,
                                                                cx,
                                                            )
                                                        },
                                                    ))
                                                    .capture_action(cx.listener(
                                                        |this, _: &InputEscape, window, cx| {
                                                            this.capture_composer_suggestion_action(
                                                                ComposerTarget::NewSession,
                                                                ComposerSuggestionAction::Dismiss,
                                                                window,
                                                                cx,
                                                            )
                                                        },
                                                    ))
                                                    .child(
                                                        Textarea::new(&self.new_session_input)
                                                            .token({
                                                                let agents = self
                                                                    .composer_agent_token_identities();
                                                                let bots = self
                                                                    .composer_bot_token_avatars();
                                                                let active = self
                                                                    .delegation_chip_range_for(
                                                                        ComposerTarget::NewSession,
                                                                        cx,
                                                                    );
                                                                move |context, _, cx| {
                                                                    render_composer_inline_token(
                                                                        context,
                                                                        &agents,
                                                                        &bots,
                                                                        active.clone(),
                                                                        cx,
                                                                    )
                                                                }
                                                            })
                                                            .appearance(false)
                                                            .h_full()
                                                            .on_token_click(cx.listener(
                                                                |this,
                                                                 event: &InlineTokenClickEvent,
                                                                 window,
                                                                 cx| {
                                                                    this.open_composer_token_reference(
                                                                        event.token().id(),
                                                                        window,
                                                                        cx,
                                                                    );
                                                                },
                                                            )),
                                                    )
                                            )
                                            .child(
                                                v_flex()
                                                    .flex_none()
                                                    .items_center()
                                                    .gap_1()
                                                    .child(
                                                        Button::new("new-session-toggle-expanded")
                                                            .xsmall()
                                                            .ghost()
                                                            .compact()
                                                            .size(px(30.0))
                                                            .icon(if self.new_session_expanded {
                                                                IconName::Minimize
                                                            } else {
                                                                IconName::Maximize
                                                            })
                                                            .tooltip(if self.new_session_expanded {
                                                                locale::text(
                                                                    "Collapse input",
                                                                    "收起输入框",
                                                                    "收合輸入框",
                                                                )
                                                            } else {
                                                                locale::text(
                                                                    "Expand input",
                                                                    "展开输入框",
                                                                    "展開輸入框",
                                                                )
                                                            })
                                                            .on_click(cx.listener(|this, _, _, cx| {
                                                                this.new_session_expanded =
                                                                    !this.new_session_expanded;
                                                                cx.notify();
                                                            })),
                                                    )
                                                    .child(self.render_message_schedule_button(
                                                        MessageScheduleTarget::NewSession,
                                                        !creation_pending,
                                                        cx,
                                                    ))
                                                    .child(self.render_new_session_rephrase_control(
                                                        !creation_pending,
                                                        cx,
                                                    ))
                                                    .child(self.render_prompt_drafts_button(
                                                        PromptDraftTarget::NewSession,
                                                        !creation_pending,
                                                        cx,
                                                    )),
                                            )
                                    )
                            .when_some(self.new_session_schedule, |this, schedule| {
                                this.child(self.render_message_schedule_draft_hint(schedule, cx))
                            })
                            .child(
                                v_flex()
                                    .min_w_0()
                                    .gap_2()
                                    .p_4()
                                    .pt_1()
                                    .when(has_agent_choices, |this| {
                                        this.child(
                                            h_flex()
                                                .min_w_0()
                                                .items_center()
                                                .justify_between()
                                                .gap_2()
                                                .child(
                                                    h_flex()
                                                        .id("new-session-runtime-controls-scroll")
                                                        .flex_1()
                                                        .min_w_0()
                                                        .items_center()
                                                        .gap_1()
                                                        .overflow_x_scroll()
                                                        .child(
                                                            Button::new(
                                                                "new-session-choose-attachments",
                                                            )
                                                            .ghost()
                                                            .compact()
                                                            .size(px(32.0))
                                                            .icon(IconName::Plus)
                                                            .tooltip(locale::text(
                                                                "Add attachments",
                                                                "添加附件",
                                                                "新增附件",
                                                            ))
                                                            .disabled(self.agent_action_pending)
                                                            .on_click(cx.listener(
                                                                |this, _, window, cx| {
                                                                    this.choose_composer_attachments(
                                                                        window, cx,
                                                                    )
                                                                },
                                                            )),
                                                        )
                                                        .children(runtime_controls_other),
                                                )
                                                .child(
                                                    h_flex()
                                                        .id("new-session-runtime-controls-cascade")
                                                        .flex_none()
                                                        .items_center()
                                                        .gap_1()
                                                        // Same badge as the session composer:
                                                        // without it the reader cannot tell
                                                        // that these controls are tuning the
                                                        // chip rather than the page.
                                                        .when_some(
                                                            delegation_subject
                                                                .as_ref()
                                                                .and_then(|mention| {
                                                                    mention.agent_id.as_ref().map(
                                                                        |agent_id| {
                                                                            mention
                                                                                .label
                                                                                .clone()
                                                                                .unwrap_or_else(
                                                                                    || {
                                                                                        agent_id
                                                                                            .to_string()
                                                                                    },
                                                                                )
                                                                        },
                                                                    )
                                                                }),
                                                            |row, agent_label| {
                                                                row.child(
                                                                    Tag::color(ColorName::Blue)
                                                                        .xsmall()
                                                                        .rounded_full()
                                                                        .h(px(20.0))
                                                                        .px_2()
                                                                        .font_medium()
                                                                        .child(locale::text(
                                                                            "Delegating to",
                                                                            "委派给",
                                                                            "委派給",
                                                                        ))
                                                                        .child(format!(
                                                                            " {agent_label}"
                                                                        )),
                                                                )
                                                            },
                                                        )
                                                        .when_some(
                                                            delegation_subject
                                                                .is_none()
                                                                .then(|| {
                                                                    self.render_new_session_readiness_indicator(cx)
                                                                })
                                                                .flatten(),
                                                            |row, indicator| row.child(indicator),
                                                        )
                                                        .child(runtime_controls_cascade),
                                                )
                                                .child(
                                                    h_flex()
                                                        .flex_none()
                                                        .items_center()
                                                        .gap_2()
                                                        .child(
                                                            Button::new("new-session-submit")
                                                                .primary()
                                                                .compact()
                                                                .size(px(40.0))
                                                                .rounded(px(20.0))
                                                                .icon(
                                                                    crate::plugin_theme_visuals::themed_icon(
                                                                        "composer_send",
                                                                        cx.theme().is_dark(),
                                                                        || Icon::new(IconName::ArrowUp),
                                                                    ),
                                                                )
                                                                .tooltip(if self.new_session_schedule.is_some() {
                                                                    locale::text("Schedule message", "定时发送", "定時傳送")
                                                                } else { strings.new_session_create })
                                                                .loading(creation_pending)
                                                                .disabled(!can_create)
                                                                .on_click(cx.listener(
                                                                    |this, _, window, cx| {
                                                                        this.submit_new_session(
                                                                            window, cx,
                                                                        )
                                                                    },
                                                                )),
                                                        ),
                                                ),
                                        )
                                    }),
                                    )
                                    .when_some(
                                        crate::plugin_theme_visuals::render_composer_border_shimmer(
                                            "new-session",
                                            cx.theme().is_dark(),
                                            false,
                                            self.plugin_reduced_motion(),
                                            20.0,
                                            window,
                                            cx,
                                        ),
                                        |this, shimmer| this.child(shimmer),
                                    )
                                    .children(
                                        crate::plugin_theme_visuals::render_composer_decorations(
                                            cx.theme().is_dark(),
                                        ),
                                    ),
                            ),
                    )
                    .child(workspace_controls),
            )
            .into_any_element();
        crate::arena::home_surface(
            &self.home_arena,
            self.ui_state.appearance.show_home_arena,
            content,
            window,
            cx,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn render_new_session_project_menu(
        &mut self,
        active_project_id: Option<&ProjectId>,
        strings: &'static Strings,
        border_color: Hsla,
        muted_color: Hsla,
        muted_foreground: Hsla,
        popover_color: Hsla,
        popover_foreground: Hsla,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active_project_id = active_project_id.cloned();
        let temporary_session_supported = self.backend.as_ref().is_some_and(|backend| {
            backend
                .capabilities()
                .workspace
                .supports(BackendOperation::WorkspaceTemporarySessionRoot)
        });
        let temporary_session_hint = if temporary_session_supported {
            strings.new_session_temporary_hint
        } else {
            strings.new_session_temporary_unavailable
        };
        let workspace_label = active_project_id
            .as_ref()
            .and_then(|project_id| {
                self.workspaces
                    .iter()
                    .find(|(project, workspace)| {
                        project.id == *project_id && !self.is_bot_home_workspace_record(workspace)
                    })
                    .map(|(project, _)| self.sidebar_project_display_name(project))
                    .or_else(|| {
                        self.sidebar_mirrors
                            .get(self.runtime_registry.active_runtime_id())
                            .and_then(|mirror| {
                                mirror
                                    .projects
                                    .iter()
                                    .find(|project| project.id == *project_id)
                            })
                            .map(|project| {
                                let record = ProjectRecord {
                                    id: project.id.clone(),
                                    name: project.name.clone(),
                                    root_path: project.root_path.clone(),
                                    created_at_ms: 0,
                                    updated_at_ms: 0,
                                };
                                self.sidebar_project_display_name(&record)
                            })
                    })
            })
            .unwrap_or_else(|| strings.new_session_working_in.to_string());
        let project_query = self
            .new_session_project_search
            .read(cx)
            .value()
            .trim()
            .to_lowercase();
        let project_groups = self.sidebar_workspace_groups(&project_query);
        let project_rows = project_groups
            .iter()
            .map(|projection| {
                let project_name = self.sidebar_project_display_name(&projection.project);
                let project_id = projection.project.id.clone();
                let project_id_string = project_id.as_str().to_string();
                let selected = active_project_id.as_ref() == Some(&project_id);
                button_with_aria_label(
                    Button::new(format!("new-session-project-{project_id_string}"))
                        .small()
                        .ghost()
                        .w_full()
                        .h(px(28.0))
                        .px_2()
                        .selected(selected)
                        .rounded(gpui_component::button::ButtonRounded::Size(px(8.0)))
                        .text_color(popover_foreground)
                        .child(
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .justify_start()
                                .gap_2()
                                .text_xs()
                                .font_normal()
                                .child(Icon::new(IconName::Folder).size(px(14.0)))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .child(project_name.clone()),
                                ),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.select_new_session_target(
                                NewSessionOpenTarget::Project(project_id.clone()),
                                window,
                                cx,
                            );
                            this.new_session_project_search
                                .update(cx, |input, cx| input.set_value("", window, cx));
                            this.set_new_session_project_menu_open(false, window, cx);
                            this.new_session_input
                                .update(cx, |input, cx| input.focus(window, cx));
                        })),
                    project_name,
                )
                .into_any_element()
            })
            .collect::<Vec<_>>();
        let project_row_count = project_rows.len();
        let project_results = v_flex()
            .min_h_0()
            .flex_1()
            .overflow_y_scrollbar()
            .scroll_gutter()
            .when(project_rows.is_empty(), |this| {
                this.child(
                    div()
                        .px_2()
                        .py_2()
                        .text_xs()
                        .text_color(muted_foreground)
                        .child(strings.new_session_no_projects),
                )
            })
            .when(!project_rows.is_empty(), |this| this.children(project_rows));
        let project_menu_open = self.new_session_project_menu_open;
        let project_menu_placement = composer_runtime_menu_placement(
            self.new_session_project_trigger_bounds,
            self.last_visibility.layout.viewport_height as f32,
            new_session_project_menu_height(project_row_count),
            NEW_SESSION_PROJECT_MENU_MAX_HEIGHT,
        );
        let project_menu_panel = v_flex()
            .id("new-session-project-menu-content")
            .track_focus(&self.new_session_project_menu_focus)
            .w(px(256.0))
            .min_w_0()
            .h(px(project_menu_placement.height))
            .min_h_0()
            .overflow_x_hidden()
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .rounded(px(8.0))
            .bg(popover_color)
            .text_color(popover_foreground)
            .shadow(vec![
                gpui::BoxShadow::new(px(0.0), px(0.0), popover_foreground.opacity(0.10))
                    .spread_radius(px(1.0)),
                gpui::BoxShadow::new(px(0.0), px(4.0), gpui::hsla(0.0, 0.0, 0.0, 0.10))
                    .blur_radius(px(6.0))
                    .spread_radius(px(-1.0)),
                gpui::BoxShadow::new(px(0.0), px(2.0), gpui::hsla(0.0, 0.0, 0.0, 0.10))
                    .blur_radius(px(4.0))
                    .spread_radius(px(-2.0)),
            ])
            .p_2()
            .child(
                div()
                    .px_2()
                    .py(px(6.0))
                    .text_xs()
                    .text_color(muted_foreground)
                    .child(strings.new_session_project_label),
            )
            .child(
                Input::new(&self.new_session_project_search)
                    .small()
                    .mb_1()
                    .h(px(32.0))
                    .bg(muted_color.opacity(0.60))
                    .prefix(
                        Icon::new(IconName::Search)
                            .small()
                            .text_color(muted_foreground),
                    ),
            )
            .child(project_results)
            // The answer for a session that belongs to no checkout. It is
            // fixed under the list rather than inside it — a search that
            // matches no project still has to leave the way out visible — and
            // it borrows the project row's geometry so the two read as one
            // set of answers.
            .child(button_with_aria_label(
                Button::new("new-session-temporary-session")
                    .small()
                    .ghost()
                    .w_full()
                    .h(px(28.0))
                    .px_2()
                    .selected(active_project_id.is_none())
                    .rounded(gpui_component::button::ButtonRounded::Size(px(8.0)))
                    .text_color(popover_foreground)
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .justify_start()
                            .gap_2()
                            .text_xs()
                            .font_normal()
                            .child(sidebar_icon("icons/vibex/box.svg").size(px(14.0)))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .child(strings.new_session_working_in),
                            ),
                    )
                    .tooltip(temporary_session_hint)
                    .disabled(self.agent_action_pending || !temporary_session_supported)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.choose_temporary_new_session(window, cx);
                        this.new_session_project_search
                            .update(cx, |input, cx| input.set_value("", window, cx));
                        this.set_new_session_project_menu_open(false, window, cx);
                        this.new_session_input
                            .update(cx, |input, cx| input.focus(window, cx));
                    })),
                strings.new_session_working_in,
            ))
            .child(
                div()
                    .mx(px(-4.0))
                    .my_1()
                    .h(px(1.0))
                    .bg(border_color.opacity(0.50)),
            )
            .child(button_with_aria_label(
                Button::new("new-session-choose-project-directory")
                    .small()
                    .ghost()
                    .w_full()
                    .h(px(28.0))
                    .px_2()
                    .rounded(gpui_component::button::ButtonRounded::Size(px(8.0)))
                    .text_color(popover_foreground)
                    .child(
                        h_flex()
                            .w_full()
                            .justify_start()
                            .gap_2()
                            .text_xs()
                            .font_normal()
                            .child(Icon::new(IconName::Plus).size(px(14.0)))
                            .child(strings.new_session_choose_project),
                    )
                    .disabled(self.agent_action_pending || self.sidebar_picker_task.is_some())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.choose_project_for_new_session(window, cx)
                    })),
                strings.new_session_choose_project,
            ));
        let project_menu_content = if self.ui_state.appearance.reduced_motion {
            if project_menu_open {
                project_menu_panel.into_any_element()
            } else {
                project_menu_panel.opacity(0.0).into_any_element()
            }
        } else if project_menu_open {
            Transition::new(NEW_SESSION_PROJECT_MENU_TRANSITION_DURATION)
                .ease(motion::MENU_IN.curve.easing())
                .slide_y(px(-8.0), px(0.0))
                .fade(0.0, 1.0)
                .apply(project_menu_panel, "new-session-project-menu-open")
                .into_any_element()
        } else {
            Transition::new(NEW_SESSION_PROJECT_MENU_TRANSITION_DURATION)
                .ease(motion::MENU_OUT.curve.easing())
                .fade(1.0, 0.0)
                .apply(
                    project_menu_panel.shadow_none(),
                    "new-session-project-menu-close",
                )
                .into_any_element()
        };
        let project_trigger_bounds_entity = cx.weak_entity();
        let workspace_trigger_content = h_flex()
            .h_full()
            .min_w_0()
            .gap(px(6.0))
            .text_xs()
            .font_medium()
            .on_prepaint(move |bounds, _, cx| {
                let _ = project_trigger_bounds_entity.update(cx, |this, cx| {
                    if this.new_session_project_trigger_bounds != Some(bounds) {
                        this.new_session_project_trigger_bounds = Some(bounds);
                        if this.new_session_project_menu_open {
                            cx.notify();
                        }
                    }
                });
            })
            .child(Icon::new(IconName::Folder).size(px(16.0)))
            .child(
                div()
                    .max_w(px(176.0))
                    .min_w_0()
                    .truncate()
                    .child(workspace_label),
            )
            .child(Icon::new(IconName::ChevronDown).size(px(14.0)));
        let workspace_trigger = Button::new("new-session-workspace-menu")
            .small()
            .ghost()
            .h(px(32.0))
            .px(px(6.0))
            .selected(project_menu_open)
            .rounded(gpui_component::button::ButtonRounded::Size(px(8.0)))
            .tooltip(strings.new_session_project_label)
            .text_color(muted_foreground)
            .when(!project_menu_open, |this| this.bg(cx.theme().transparent))
            .when(project_menu_open, |this| {
                this.bg(muted_color).text_color(popover_foreground)
            })
            .child(workspace_trigger_content)
            .disabled(self.agent_action_pending);
        Popover::new("new-session-project-menu")
            .appearance(false)
            .anchor(project_menu_placement.anchor)
            .open(self.new_session_project_menu_mounted)
            .on_open_change(cx.listener(|this, open, window, cx| {
                this.set_new_session_project_menu_open(*open, window, cx)
            }))
            .trigger(workspace_trigger)
            .child(project_menu_content)
            // 0.7.0 measures the trigger gap with `offset`; the anchor alone
            // picks the side. The legacy `top`/`bottom` inset would add to it.
            .offset(px(project_menu_placement.trigger_offset))
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_new_session_folder_control(
        &self,
        border_color: Hsla,
        muted_foreground: Hsla,
        popover_color: Hsla,
        popover_foreground: Hsla,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        // The filing control speaks for where the draft will be filed. Its
        // choices belong to the draft's project, so a project switch reloads
        // them, and a project without folders or groups simply offers none —
        // which is what hides the control entirely.
        let folder_choices = self.new_session_folder_choices();
        let folder_choice_targets = folder_choices
            .iter()
            .map(|choice| choice.target.clone())
            .collect::<Vec<_>>();
        // A folder or group row's new-chat action pre-selects a destination the
        // project may already have offered, so the remembered answer is read
        // from the draft rather than cached: the trigger simply shows what the
        // draft will be filed under.
        let active_filing_target = self
            .new_session_group_id
            .clone()
            .map(NewSessionFilingTarget::Group)
            .or_else(|| {
                self.new_session_folder_id
                    .clone()
                    .map(NewSessionFilingTarget::Folder)
            })
            .filter(|target| folder_choice_targets.contains(target));
        let folder_has_choices = !folder_choice_targets.is_empty();
        // The remembered destination can name one the draft's project does not
        // offer — the reader switched projects while a row-started draft was
        // open. Filing nowhere is the honest answer, and the trigger already
        // reads as the project root for it.
        let folder_trigger_label = active_filing_target
            .as_ref()
            .and_then(|target| {
                folder_choices
                    .iter()
                    .find(|choice| &choice.target == target)
            })
            .map(|choice| choice.label.clone())
            .unwrap_or_else(|| {
                locale::text("Project root", "项目根目录", "專案根目錄").to_string()
            });
        // A group wears the layers glyph the sidebar's group rows and menus
        // use, so the two kinds of destination never read as one.
        let folder_trigger_icon = if active_filing_target
            .as_ref()
            .is_some_and(NewSessionFilingTarget::is_group)
        {
            sidebar_icon("icons/vibex/layers.svg").size(px(14.0))
        } else {
            Icon::new(IconName::Folder).size(px(14.0))
        };
        // The trigger is a ghost button like the project and location triggers
        // beside it: this row answers "where does this session run and where is
        // it filed", and three bordered selects there read as three forms. The
        // icon, label and chevron order is the same one those two use.
        let folder_trigger = Button::new("new-session-folder-menu")
            .xsmall()
            .ghost()
            .h(px(32.0))
            .px_2()
            .selected(self.new_session_folder_menu_open)
            .text_color(muted_foreground)
            .tooltip(locale::text(
                "Folder or group this session is filed under",
                "会话所属文件夹或会话组",
                "會話所屬資料夾或會話組",
            ))
            .child(
                h_flex()
                    .gap(px(6.0))
                    // The project trigger leads with the same folder glyph and
                    // chevron, so the two triggers read as one column of
                    // "where" answers rather than two unrelated menus.
                    .child(folder_trigger_icon)
                    .child(
                        div()
                            .max_w(px(140.0))
                            .min_w_0()
                            .truncate()
                            .child(folder_trigger_label),
                    )
                    .child(Icon::new(IconName::ChevronDown).size(px(13.0))),
            )
            .disabled(self.agent_action_pending);
        let folder_rows = folder_choices
            .iter()
            .map(|choice| {
                let selected = active_filing_target.as_ref() == Some(&choice.target);
                let target = choice.target.clone();
                let target_id = target.id().to_string();
                let row_icon = if target.is_group() {
                    sidebar_icon("icons/vibex/layers.svg").size(px(14.0))
                } else {
                    Icon::new(IconName::Folder).size(px(14.0))
                };
                Button::new(format!("new-session-folder-{target_id}"))
                    .small()
                    .ghost()
                    .w_full()
                    .h(px(32.0))
                    .px_2()
                    .selected(selected)
                    .rounded(gpui_component::button::ButtonRounded::Size(px(7.0)))
                    .text_color(popover_foreground)
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .gap_2()
                            .child(
                                h_flex()
                                    .min_w_0()
                                    .gap_2()
                                    // A nested folder is indented by its depth,
                                    // so the menu reads as the tree the sidebar
                                    // draws rather than a flat list of names.
                                    .pl(px(choice.depth as f32 * 12.0))
                                    .child(row_icon)
                                    .child(div().min_w_0().truncate().child(choice.label.clone())),
                            )
                            .when(selected, |this| {
                                this.child(Icon::new(IconName::Check).size(px(14.0)))
                            }),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        match target.clone() {
                            NewSessionFilingTarget::Folder(folder_id) => {
                                this.set_new_session_folder(Some(folder_id), cx);
                            }
                            NewSessionFilingTarget::Group(group_id) => {
                                this.set_new_session_group(Some(group_id), cx);
                            }
                        }
                        this.new_session_folder_menu_open = false;
                        this.new_session_input
                            .update(cx, |input, cx| input.focus(window, cx));
                    }))
                    .into_any_element()
            })
            .collect::<Vec<_>>();
        // Filing at the project root is a real answer — it is what a draft gets
        // when the reader never picks a destination — so it is offered as its
        // own row instead of being reachable only by clearing a selection.
        let folder_root_row = {
            let selected = active_filing_target.is_none();
            Button::new("new-session-folder-root")
                .small()
                .ghost()
                .w_full()
                .h(px(32.0))
                .px_2()
                .selected(selected)
                .rounded(gpui_component::button::ButtonRounded::Size(px(7.0)))
                .text_color(popover_foreground)
                .child(
                    h_flex()
                        .w_full()
                        .justify_between()
                        .gap_2()
                        .child(
                            h_flex()
                                .min_w_0()
                                .gap_2()
                                .child(Icon::new(IconName::Folder).size(px(14.0)))
                                .child(div().min_w_0().truncate().child(locale::text(
                                    "Project root",
                                    "项目根目录",
                                    "專案根目錄",
                                ))),
                        )
                        .when(selected, |this| {
                            this.child(Icon::new(IconName::Check).size(px(14.0)))
                        }),
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.set_new_session_folder(None, cx);
                    this.set_new_session_group(None, cx);
                    this.new_session_folder_menu_open = false;
                    this.new_session_input
                        .update(cx, |input, cx| input.focus(window, cx));
                }))
                .into_any_element()
        };
        let folder_panel = v_flex()
            .w(px(260.0))
            .min_w_0()
            .max_h(window.viewport_size().height - px(16.0))
            .overflow_y_scrollbar()
            .rounded(px(8.0))
            .border_1()
            .border_color(border_color)
            .bg(popover_color)
            .p_2()
            .scroll_gutter()
            .text_color(popover_foreground)
            .shadow_lg()
            .child(folder_root_row)
            .children(folder_rows);
        folder_has_choices.then(|| {
            Popover::new("new-session-folder-menu")
                .appearance(false)
                .anchor(Anchor::TopLeft)
                .open(self.new_session_folder_menu_open)
                .on_open_change(cx.listener(|this, open, _, cx| {
                    this.new_session_folder_menu_open = *open;
                    cx.notify();
                }))
                .trigger(folder_trigger)
                .child(folder_panel)
                .into_any_element()
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn render_new_session_worktree_settings_panel(
        &self,
        active_project_id: Option<&ProjectId>,
        worktree_ready: bool,
        input_color: Hsla,
        muted_foreground: Hsla,
        popover_foreground: Hsla,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> (Div, f32, bool, bool) {
        let active_project_id = active_project_id.cloned();
        let custom_path = self.new_session_workspace.worktree_path.trim();
        let custom_path_invalid = self.new_session_workspace.path_touched
            && (custom_path.is_empty()
                || custom_path.len() > 4_096
                || custom_path.chars().any(char::is_control)
                || !custom_worktree_path_is_absolute(custom_path));
        let worktree_name = self.new_session_workspace.worktree_name.trim();
        let worktree_name_invalid = worktree_name.is_empty()
            || worktree_name.len() > 128
            || worktree_name.chars().any(char::is_control);
        let default_worktree = active_project_id.as_ref().is_some_and(|project_id| {
            self.ui_state
                .sidebar
                .project_location_preferences
                .get(project_id.as_str())
                == Some(&NewSessionLocation::NewWorktree)
        });
        let branch_preview = self.new_session_workspace.branch_name();
        let path_preview = self.new_session_workspace.worktree_path.clone();
        let settings_disabled = self.agent_action_pending
            || self
                .new_session_workspace
                .submission
                .created_workspace
                .is_some();
        let settings_panel_width =
            (f32::from(window.viewport_size().width) - 24.0).clamp(280.0, 360.0);
        let settings_panel = v_flex()
            .w_full()
            .min_w_0()
            .gap_3()
            .px_2()
            .pt_3()
            .pb_2()
            .text_color(popover_foreground)
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(div().text_sm().font_semibold().child(locale::text(
                        "Worktree settings",
                        "Worktree 设置",
                        "Worktree 設定",
                    )))
                    .child(
                        Button::new("new-session-worktree-restore-auto")
                            .xsmall()
                            .ghost()
                            .compact()
                            .w(px(28.0))
                            .h(px(28.0))
                            .icon(IconName::Undo)
                            .tooltip(locale::text(
                                "Restore automatic values",
                                "恢复自动值",
                                "還原自動值",
                            ))
                            .disabled(settings_disabled)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.restore_new_session_worktree_auto_values(window, cx)
                            })),
                    ),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted_foreground)
                            .child(locale::text(
                                "Worktree name",
                                "Worktree 名称",
                                "Worktree 名稱",
                            )),
                    )
                    .child(
                        Input::new(&self.new_session_worktree_name_input)
                            .small()
                            .h(px(32.0))
                            .border_color(if worktree_name_invalid {
                                cx.theme().danger
                            } else {
                                input_color
                            })
                            .disabled(settings_disabled),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(muted_foreground)
                            .child(format!(
                                "{}: {branch_preview}",
                                locale::text("Branch", "分支", "分支")
                            )),
                    ),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted_foreground)
                            .child(locale::text("Path", "路径", "路徑")),
                    )
                    .child(
                        Input::new(&self.new_session_worktree_path_input)
                            .small()
                            .h(px(32.0))
                            .border_color(if custom_path_invalid {
                                cx.theme().danger
                            } else {
                                input_color
                            })
                            .disabled(settings_disabled),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .text_xs()
                            .text_color(if custom_path_invalid {
                                cx.theme().danger
                            } else {
                                muted_foreground
                            })
                            .child(if custom_path_invalid {
                                locale::text(
                                    "Choose an absolute path",
                                    "请选择绝对路径",
                                    "請選擇絕對路徑",
                                )
                                .to_string()
                            } else {
                                path_preview
                            }),
                    ),
            )
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(div().min_w_0().text_xs().child(locale::text(
                        "Default to a new Worktree for this Project",
                        "此项目默认新建 Worktree",
                        "此專案預設新增 Worktree",
                    )))
                    .child(
                        Switch::new("new-session-default-worktree")
                            .small()
                            .checked(default_worktree)
                            .disabled(settings_disabled || !worktree_ready)
                            .on_click(cx.listener(|this, enabled, _, cx| {
                                this.set_new_session_default_worktree(*enabled, cx)
                            })),
                    ),
            );
        (
            settings_panel,
            settings_panel_width,
            custom_path_invalid,
            worktree_name_invalid,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn render_new_session_instance_control(
        &self,
        border_color: Hsla,
        muted_color: Hsla,
        muted_foreground: Hsla,
        popover_color: Hsla,
        popover_foreground: Hsla,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        (!self.runtime_registry.runtimes.is_empty()).then(|| {
            let active_or_pending_id = self
                .runtime_switch_pending
                .as_deref()
                .unwrap_or_else(|| self.runtime_registry.active_runtime_id())
                .to_string();
            let switching = self.runtime_switch_pending.is_some();
            let active_instance_label = self.runtime_display_label(&active_or_pending_id);
            let active_is_remote = active_or_pending_id != LOCAL_RUNTIME_ID;
            let active_os_kind = if active_is_remote {
                self.remote_runtime_os_kind(&active_or_pending_id)
            } else {
                self.local_runtime_os_kind()
            };
            let active_has_conflict = active_is_remote
                && self
                    .runtime_pool
                    .pending_home_conflict(&active_or_pending_id)
                    .is_some();
            let active_online = self.is_runtime_online(&active_or_pending_id);
            let active_dot_color = if active_has_conflict {
                cx.theme().warning
            } else if active_online {
                cx.theme().success
            } else {
                cx.theme().muted_foreground.opacity(0.45)
            };
            let active_host_icon = Icon::default()
                .path(runtime_os_icon_path(active_os_kind, !active_is_remote))
                .size(px(14.0));
            let instance_menu_open = self.new_session_instance_menu_open;
            let instance_trigger = Button::new("new-session-instance-menu")
                .small()
                .ghost()
                .h(px(32.0))
                .px(px(6.0))
                .selected(instance_menu_open)
                .rounded(gpui_component::button::ButtonRounded::Size(px(8.0)))
                .tooltip(locale::text("Target instance", "目标实例", "目標執行個體"))
                .text_color(muted_foreground)
                .when(!instance_menu_open, |this| this.bg(cx.theme().transparent))
                .when(instance_menu_open, |this| {
                    this.bg(muted_color).text_color(popover_foreground)
                })
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(if switching {
                            Spinner::new().xsmall().into_any_element()
                        } else {
                            div()
                                .size(px(6.0))
                                .rounded_full()
                                .bg(active_dot_color)
                                .flex_none()
                                .into_any_element()
                        })
                        .child(active_host_icon)
                        .child(
                            div()
                                .max_w(px(148.0))
                                .min_w_0()
                                .truncate()
                                .child(active_instance_label),
                        )
                        .child(Icon::new(IconName::ChevronDown).size(px(14.0))),
                )
                .disabled(self.agent_action_pending || switching);

            let mut instance_entries = Vec::with_capacity(1 + self.runtime_registry.runtimes.len());
            instance_entries.push((
                LOCAL_RUNTIME_ID.to_string(),
                self.local_runtime_label(),
                false,
                self.local_runtime_os_kind(),
                false,
                false,
                self.is_runtime_online(LOCAL_RUNTIME_ID),
                false,
            ));
            for rt in &self.runtime_registry.runtimes {
                let os_kind = self.remote_runtime_os_kind(&rt.id);
                let is_wsl = self.wsl_runtime_labels.contains_key(&rt.id);
                let is_ssh = self.ssh_profile_for_runtime(&rt.id).is_some();
                let online = self.is_runtime_online(&rt.id);
                let has_conflict = self.runtime_pool.pending_home_conflict(&rt.id).is_some();
                instance_entries.push((
                    rt.id.clone(),
                    rt.display_label(),
                    true,
                    os_kind,
                    is_wsl,
                    is_ssh,
                    online,
                    has_conflict,
                ));
            }
            let instance_rows = instance_entries
                .into_iter()
                .map(
                    |(rt_id, label, is_remote, os_kind, is_wsl, is_ssh, online, has_conflict)| {
                        let selected = active_or_pending_id == rt_id;
                        let target_id = rt_id.clone();
                        let dot_color = if has_conflict {
                            cx.theme().warning
                        } else if online {
                            cx.theme().success
                        } else {
                            cx.theme().muted_foreground.opacity(0.45)
                        };
                        let row_icon = Icon::default()
                            .path(runtime_os_icon_path(os_kind, !is_remote))
                            .size(px(14.0));
                        let tag = if has_conflict {
                            locale::text("Action needed", "待处理", "待處理")
                        } else if !online {
                            locale::text("Offline", "离线", "離線")
                        } else if !is_remote {
                            locale::text("Local", "本机", "本機")
                        } else if is_wsl {
                            "WSL"
                        } else if is_ssh {
                            "SSH"
                        } else {
                            locale::text("Remote", "远程", "遠端")
                        };
                        Button::new(format!("new-session-instance-{rt_id}"))
                            .small()
                            .ghost()
                            .w_full()
                            .h(px(32.0))
                            .px_2()
                            .selected(selected)
                            .rounded(gpui_component::button::ButtonRounded::Size(px(7.0)))
                            .text_color(popover_foreground)
                            .child(
                                h_flex()
                                    .w_full()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(
                                        h_flex()
                                            .min_w_0()
                                            .items_center()
                                            .gap_2()
                                            .child(row_icon)
                                            .child(div().min_w_0().truncate().child(label)),
                                    )
                                    .child(
                                        h_flex()
                                            .flex_none()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(
                                                div()
                                                    .size(px(6.0))
                                                    .rounded_full()
                                                    .bg(dot_color)
                                                    .flex_none(),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(muted_foreground)
                                                    .child(tag),
                                            )
                                            .when(selected, |this| {
                                                this.child(
                                                    Icon::new(IconName::Check).size(px(14.0)),
                                                )
                                            }),
                                    ),
                            )
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.new_session_instance_menu_open = false;
                                let already_active = this.runtime_registry.active_runtime_id()
                                    == target_id.as_str()
                                    && (target_id == LOCAL_RUNTIME_ID
                                        || this.remote_client.is_some());
                                if !already_active {
                                    this.open_new_session_on_runtime(target_id.clone(), window, cx);
                                }
                                this.new_session_input
                                    .update(cx, |input, cx| input.focus(window, cx));
                                cx.notify();
                            }))
                            .into_any_element()
                    },
                )
                .collect::<Vec<_>>();
            let instance_panel = v_flex()
                .w(px(260.0))
                .min_w_0()
                .max_h(window.viewport_size().height - px(16.0))
                .overflow_y_scrollbar()
                .rounded(px(8.0))
                .border_1()
                .border_color(border_color)
                .bg(popover_color)
                .p_2()
                .scroll_gutter()
                .text_color(popover_foreground)
                .shadow_lg()
                .children(instance_rows);
            Popover::new("new-session-instance-popover")
                .appearance(false)
                .anchor(Anchor::TopLeft)
                .open(self.new_session_instance_menu_open)
                .on_open_change(cx.listener(|this, open, _, cx| {
                    this.new_session_instance_menu_open = *open;
                    cx.notify();
                }))
                .trigger(instance_trigger)
                .child(instance_panel)
                .into_any_element()
        })
    }

    pub(in crate::app) fn show_turn_preview_rail(&mut self, cx: &mut Context<Self>) {
        if !self.turn_preview_rail_visible {
            self.turn_preview_rail_visible = true;
            let session_id = self.timeline.session_id.clone();
            self.notify_turn_preview_rail_view_for(session_id.as_ref(), cx);
        }
    }

    pub(in crate::app) fn handle_turn_preview_rail_hover(
        &mut self,
        hovered: bool,
        cx: &mut Context<Self>,
    ) {
        if !hovered && (self.turn_preview_rail_visible || self.turn_preview_active_index.is_some())
        {
            self.turn_preview_rail_visible = false;
            self.turn_preview_active_index = None;
            let session_id = self.timeline.session_id.clone();
            self.notify_turn_preview_rail_view_for(session_id.as_ref(), cx);
        }
    }

    pub(in crate::app) fn set_turn_preview_active_index(
        &mut self,
        index: usize,
        hovered: bool,
        cx: &mut Context<Self>,
    ) {
        let next = if hovered {
            Some(index)
        } else if self.turn_preview_active_index == Some(index) {
            None
        } else {
            self.turn_preview_active_index
        };
        if self.turn_preview_active_index != next {
            self.turn_preview_active_index = next;
            let session_id = self.timeline.session_id.clone();
            self.notify_turn_preview_rail_view_for(session_id.as_ref(), cx);
        }
    }

    /// Renders the conversation turn preview rail.
    ///
    /// The rail answers two independent questions. Where is the pointer — the
    /// hovered slot, which also opens its preview card — and where is the
    /// reader: every slot whose turn the timeline viewport shows keeps the
    /// reading emphasis, so a viewport that straddles a turn boundary lights
    /// every turn it holds at once.
    ///
    /// `pinned` means the pane's left gutter is wide enough to hold the rail:
    /// the rail then stays on screen as a reading aid, and only its preview
    /// card still answers the pointer. Without that gutter the rail falls back
    /// to revealing itself from the pane edge, which is the only place left for
    /// it.
    ///
    /// `index` is the session's turn index, which is what lets the rail number
    /// and label turns the window does not hold. Without it the rail falls back
    /// to the loaded turns, which is the shape it had before the read existed.
    pub(in crate::app) fn render_agent_turn_preview_rail(
        &mut self,
        index: Option<&RailTurnIndex>,
        turns: &[Rc<TimelineConversationTurn>],
        pinned: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rail_session_id = self.timeline.session_id.clone();
        let locale = self.resolved_locale();
        let reduced_motion = self.ui_state.appearance.reduced_motion;
        let foreground = cx.theme().foreground;
        let muted_foreground = cx.theme().muted_foreground;
        let popover = cx.theme().popover;
        let muted = cx.theme().muted;
        let border = cx.theme().border;
        let ring = cx.theme().ring;
        let background = cx.theme().background;
        let is_dark = cx.theme().is_dark();
        let card_width = (self.last_visibility.layout.viewport_width as f32
            - AGENT_TURN_PREVIEW_CARD_VIEWPORT_INSET)
            .clamp(
                AGENT_TURN_PREVIEW_CARD_MIN_WIDTH,
                AGENT_TURN_PREVIEW_CARD_MAX_WIDTH,
            );
        let card_background = if is_dark { muted } else { popover };
        let empty_message = match locale {
            locale::ResolvedLocale::En => "Empty message",
            locale::ResolvedLocale::ZhCn => "空消息",
            locale::ResolvedLocale::ZhTw => "空訊息",
            _ => "Empty message",
        };

        // The rail only builds its slots while it is on screen, and a
        // conversation long enough to overshoot the lane is sampled rather than
        // truncated, so an unrevealed rail costs one empty vector and a
        // revealed one costs a bounded number of element trees. Continuation
        // turns never open a slot: the rail numbers only the user turns that
        // own them.
        let rail_revealed = pinned || self.turn_preview_rail_visible;
        let rail_entries = if rail_revealed {
            agent_turn_preview_rail_entries(turns)
        } else {
            Vec::new()
        };
        let rail_slots = if rail_revealed {
            agent_turn_preview_rail_slots(index, turns)
        } else {
            Vec::new()
        };
        let rail_turn_count = rail_slots.len();
        let active_index = self
            .turn_preview_active_index
            .filter(|index| *index < rail_turn_count);
        // The reader's second signal besides the pointer: every turn the
        // timeline viewport currently shows. Both edges come from the scroll
        // handle the virtual list is tracking, so the highlighted band follows
        // the conversation as it scrolls instead of waiting for a hover. A rail
        // that is not on screen has no slot to light, so it does not walk the
        // row table either.
        let visible_slots = if rail_slots.is_empty() {
            0..0
        } else {
            let visible_rows = timeline_visible_row_range(
                self.timeline_row_sizes
                    .iter()
                    .map(|row_size| f32::from(row_size.height)),
                f32::from(self.timeline_scroll.scroll_px_offset_for_scrollbar().y),
                self.timeline_list_padding_top_px,
                f32::from(self.timeline_scroll.viewport_bounds().size.height),
            );
            let visible_turns = agent_turn_preview_rail_visible_slots(&rail_entries, visible_rows);
            agent_turn_preview_rail_slot_range(&rail_entries, &rail_slots, visible_turns)
        };
        // One slot per turn of the conversation, not per turn of the window.
        // The lane spreads what fits and, once a slot would be too thin to aim
        // at, stops compressing and scrolls instead: a conversation with
        // hundreds of turns still opens every one of them to the pointer.
        let lane_height = f32::from(self.timeline_scroll.viewport_bounds().size.height);
        let slot_pitch = if rail_turn_count <= 1 {
            AGENT_TURN_PREVIEW_ITEM_MAX_HEIGHT
        } else {
            (lane_height / rail_turn_count as f32).clamp(
                AGENT_TURN_PREVIEW_MIN_SLOT_PITCH,
                AGENT_TURN_PREVIEW_ITEM_MAX_HEIGHT,
            )
        };
        let rail_scrolls = rail_turn_count as f32 * slot_pitch > lane_height + 0.5;
        // Reading the prompt back for the card is a detail read, one turn at a
        // time: the index carries a label, the message itself stays in the
        // store until a slot is actually pointed at.
        let items = {
            let preview_text = &self.rail_turn_preview_text;
            rail_slots
                .iter()
                .enumerate()
                .map(|(preview_index, slot)| {
                    let turn_number = slot.turn_number;
                    let sequence = slot.sequence;
                    let label = format!("#{turn_number}");
                    let loaded_turn = slot
                        .loaded_turn_index
                        .and_then(|turn_index| turns.get(turn_index));
                    let loaded = loaded_turn.is_some();
                    let (title, message, file_paths) = match loaded_turn {
                        Some(turn) => {
                            let content = agent_turn_preview_content(turn, &label, empty_message);
                            (content.title, content.message, content.file_paths)
                        }
                        // A turn the window does not hold still has a label and,
                        // once the pointer has asked for it, its prompt text.
                        None => {
                            let slot_title = slot
                                .index_position
                                .and_then(|position| {
                                    index.and_then(|index| index.entries.get(position))
                                })
                                .map(|entry| entry.title.as_str())
                                .unwrap_or_default();
                            let title = (!slot_title.is_empty())
                                .then(|| compact_agent_turn_preview_message(slot_title))
                                .filter(|title| !title.is_empty())
                                .unwrap_or_else(|| label.clone());
                            let message = preview_text
                                .get(&sequence)
                                .map(|text| compact_agent_turn_preview_message(text))
                                .unwrap_or_default();
                            (title, message, Vec::new())
                        }
                    };
                    let aria_label = match locale {
                        locale::ResolvedLocale::En => {
                            format!("Jump to turn {turn_number}: {title}")
                        }
                        locale::ResolvedLocale::ZhCn => {
                            format!("跳转到第 {turn_number} 轮：{title}")
                        }
                        locale::ResolvedLocale::ZhTw => {
                            format!("跳轉到第 {turn_number} 輪：{title}")
                        }
                        _ => {
                            format!("Jump to turn {turn_number}: {title}")
                        }
                    };
                    let hovered = active_index == Some(preview_index);
                    // The pointer owns one slot outright: the longest, brightest
                    // bar and the preview card that goes with it. Every slot the
                    // viewport shows keeps the reading emphasis instead of fading
                    // with its distance to the pointer, otherwise scrolling across
                    // a turn boundary would light one turn and dim the other the
                    // reader can see just as well. That emphasis is a reading
                    // marker rather than a second selection, so it stays well under
                    // the pointer's brightness: on screen for orientation, never
                    // competing with the slot the pointer is actually on.
                    let (line_width, line_height, line_color) = if hovered {
                        (26.4, 2.88, foreground)
                    } else if visible_slots.contains(&preview_index) {
                        (23.2, 2.88, foreground.opacity(0.5))
                    } else {
                        match active_index.map(|active| active.abs_diff(preview_index)) {
                            Some(1) => (20.0, 2.24, muted_foreground.opacity(0.48)),
                            Some(2) => (16.8, 2.24, muted_foreground.opacity(0.34)),
                            _ => (14.4, 2.24, muted_foreground.opacity(0.24)),
                        }
                    };

                    let preview_card = hovered.then(|| {
                        let card_shadow = if is_dark {
                            vec![
                                gpui::BoxShadow::new(px(0.0), px(8.0), gpui::black().opacity(0.24))
                                    .blur_radius(px(22.0)),
                            ]
                        } else {
                            vec![
                                gpui::BoxShadow::new(px(0.0), px(1.0), background.opacity(0.70)),
                                gpui::BoxShadow::new(px(0.0), px(8.0), foreground.opacity(0.10))
                                    .blur_radius(px(24.0)),
                            ]
                        };
                        let remaining_file_count = file_paths
                            .len()
                            .saturating_sub(AGENT_TURN_PREVIEW_VISIBLE_FILE_COUNT);
                        let file_items = file_paths
                            .iter()
                            .take(AGENT_TURN_PREVIEW_VISIBLE_FILE_COUNT)
                            .map(|path| {
                                h_flex()
                                    .min_w_0()
                                    .max_w(px(112.0))
                                    .items_center()
                                    .gap(px(5.0))
                                    .child(
                                        Icon::default()
                                            .path("icons/vibex/file-code.svg")
                                            .size(px(12.0))
                                            .text_color(muted_foreground),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .text_ellipsis()
                                            .child(agent_file_display_name(path)),
                                    )
                                    .into_any_element()
                            })
                            .collect::<Vec<_>>();
                        let file_summary = (!file_items.is_empty()).then(|| {
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .items_center()
                                .gap(px(12.0))
                                .pt(px(2.0))
                                .overflow_hidden()
                                .text_xs()
                                .line_height(gpui::relative(1.45))
                                .text_color(muted_foreground)
                                .children(file_items)
                                .when(remaining_file_count > 0, |this| {
                                    this.child(
                                        div().flex_none().child(format!("+{remaining_file_count}")),
                                    )
                                })
                        });
                        let card_anchor_y = if file_summary.is_some() { -64.0 } else { -53.0 };
                        let card = v_flex()
                            .relative()
                            .w(px(card_width))
                            .min_w_0()
                            .gap(px(4.0))
                            .rounded(px(14.0))
                            .border_1()
                            .border_color(if is_dark {
                                border.opacity(0.0)
                            } else {
                                border.opacity(0.72)
                            })
                            .bg(card_background)
                            .px(px(10.0))
                            .py(px(12.0))
                            .text_color(foreground)
                            .shadow(card_shadow)
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .line_clamp(1)
                                    .text_sm()
                                    .line_height(gpui::relative(1.4))
                                    .font_weight(FontWeight(550.0))
                                    .child(title.clone()),
                            )
                            .when(!message.is_empty(), |this| {
                                this.child(
                                    div()
                                        .w_full()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .whitespace_normal()
                                        .line_clamp(3)
                                        .text_sm()
                                        .line_height(gpui::relative(1.5))
                                        .text_color(muted_foreground)
                                        .child(message.clone()),
                                )
                            })
                            .when_some(file_summary, |this, summary| this.child(summary));
                        // No entrance transition of its own. The card is mounted
                        // inside the hovered slot, so moving to the next tick
                        // unmounts it there and mounts it again under that slot's
                        // id — an id-keyed oneshot would restart from transparent
                        // on every switch and read as the card blinking instead of
                        // its content changing. The rail's own reveal still brings
                        // the first card in; afterwards a switch is a plain swap.
                        div()
                            .absolute()
                            .top_1_2()
                            .left(px(36.8))
                            .child(div().relative().top(px(card_anchor_y)).child(card))
                    });

                    let hover_session_id = rail_session_id.clone();
                    let click_session_id = rail_session_id.clone();
                    h_flex()
                        .id(format!("turn-preview-{preview_index}"))
                        .relative()
                        .w_full()
                        .min_w_0()
                        .items_center()
                        .justify_start()
                        .when(rail_turn_count == 1, |this| this.h(px(32.0)).flex_none())
                        .when(rail_turn_count > 1, |this| {
                            this.h(px(slot_pitch))
                                .max_h(px(AGENT_TURN_PREVIEW_ITEM_MAX_HEIGHT))
                                .flex_none()
                        })
                        .cursor_pointer()
                        .focusable()
                        .tab_stop(true)
                        .role(Role::Button)
                        .aria_label(aria_label)
                        .focus_visible(move |style| style.bg(ring.opacity(0.08)))
                        .on_hover(cx.listener(move |this, hovered, _, cx| {
                            this.with_session_view_for_render(hover_session_id.as_ref(), |this| {
                                this.set_turn_preview_active_index(preview_index, *hovered, cx);
                                if *hovered && !loaded {
                                    this.request_rail_turn_preview_text(sequence, cx);
                                }
                            });
                        }))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.with_session_view_for_render(click_session_id.as_ref(), |this| {
                                this.activate_rail_turn(sequence, cx);
                            });
                        }))
                        .child(
                            div()
                                .debug_selector(move || {
                                    format!("turn-preview-tick-{preview_index}")
                                })
                                .ml(px(5.6))
                                .w(px(line_width))
                                .h(px(line_height))
                                .flex_none()
                                .rounded_full()
                                .bg(line_color),
                        )
                        .when_some(preview_card, |this, card| this.child(card))
                        .into_any_element()
                })
                .collect::<Vec<_>>()
        };

        let list = v_flex()
            .id("agent-turn-preview-rail-list")
            .relative()
            .size_full()
            .min_h_0()
            .gap_0()
            .when(!rail_scrolls, |this| this.justify_center())
            .when(rail_scrolls, |this| this.overflow_y_scroll())
            .children(items);
        // A pinned rail is a standing surface, not a reveal: it is on screen
        // from the first frame, so only the hover-revealed one animates in.
        let list = if reduced_motion || pinned {
            list.into_any_element()
        } else {
            Transition::new(AGENT_TURN_PREVIEW_RAIL_TRANSITION_DURATION)
                .ease(motion::EASE_OUT_EXPO.easing())
                .slide_x(px(-5.6), px(0.0))
                .fade(0.0, 1.0)
                .apply(list, "agent-turn-preview-rail-open")
                .into_any_element()
        };

        let navigation_label = match locale {
            locale::ResolvedLocale::En => "Conversation turn preview",
            locale::ResolvedLocale::ZhCn => "对话轮次预览",
            locale::ResolvedLocale::ZhTw => "對話輪次預覽",
            _ => "Conversation turn preview",
        };

        let rail_hover_session_id = rail_session_id.clone();
        let trigger_hover_session_id = rail_session_id;
        div()
            .id("agent-turn-preview-rail")
            .debug_selector(|| "agent-turn-preview-rail".to_string())
            .absolute()
            .top_0()
            .bottom_0()
            .left_0()
            .w(px(AGENT_TURN_PREVIEW_RAIL_WIDTH))
            .role(Role::Navigation)
            .aria_label(navigation_label)
            .on_hover(cx.listener(move |this, hovered, _, cx| {
                this.with_session_view_for_render(rail_hover_session_id.as_ref(), |this| {
                    this.handle_turn_preview_rail_hover(*hovered, cx);
                });
            }))
            // The edge trigger is the hover reveal's own affordance. A pinned
            // rail is already up, so the strip would only add a dead hover
            // target over the content's gutter.
            .when(!pinned, |this| {
                let trigger_hover_session_id = trigger_hover_session_id.clone();
                this.child(
                    div()
                        .id("agent-turn-preview-edge-trigger")
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left_0()
                        .w(px(AGENT_TURN_PREVIEW_EDGE_TRIGGER_WIDTH))
                        .on_hover(cx.listener(move |this, hovered, _, cx| {
                            if *hovered {
                                this.with_session_view_for_render(
                                    trigger_hover_session_id.as_ref(),
                                    |this| {
                                        this.show_turn_preview_rail(cx);
                                    },
                                );
                            }
                        })),
                )
            })
            .when(rail_revealed, |this| {
                this.child(
                    div()
                        .absolute()
                        .top(px(24.0))
                        .bottom(px(24.0))
                        .left(px(7.2))
                        .right_0()
                        .child(list),
                )
            })
            .into_any_element()
    }

    pub(in crate::app) fn render_agent_workbench(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.render_agent_workbench_for(true, window, cx)
    }

    pub(in crate::app) fn capture_timeline_shell_snapshot(
        &mut self,
        cx: &mut Context<Self>,
    ) -> TimelineShellSnapshot {
        let live_session_id = self.timeline.session_id.clone();
        let surface_view = self.ensure_timeline_surface_view(live_session_id.as_ref(), cx);
        let composer_view = self.ensure_composer_view(live_session_id.as_ref(), true, false, cx);
        let rail_view = self
            .ui_state
            .session
            .turn_preview_rail
            .then(|| self.ensure_turn_preview_rail_view(live_session_id.as_ref(), cx));
        let composer_fullscreen = if self.composer_terminal_mode {
            self.composer_terminal_expanded
        } else {
            self.composer_expanded
        };
        let bottom_control =
            (self.timeline_bottom_control.mounted && !composer_fullscreen).then(|| {
                TimelineBottomControlSnapshot {
                    visible: self.timeline_bottom_control.visible,
                    unread_count: self.timeline_follow.unread_count,
                    locale: self.resolved_locale(),
                    reduced_motion: self.ui_state.appearance.reduced_motion,
                }
            });
        TimelineShellSnapshot {
            session_id: live_session_id,
            passthrough_safe: self.last_timeline_shell_passthrough_safe,
            floating_sheets: self.is_floating_sheets_style(),
            locked_content_width: self.timeline_dock_locked_width,
            timeline_scroll: self.timeline_scroll.clone(),
            surface_view,
            composer_view,
            rail_view,
            bottom_control,
            live_label_frame_gate: self.live_label_frame_gate.clone(),
        }
    }

    pub(in crate::app) fn runtime_controls_banner_visible(
        &self,
        session_id: Option<&VibexSessionId>,
    ) -> bool {
        let Some(state) = self.runtime_selection.as_ref() else {
            return false;
        };
        if session_id.is_some_and(|session_id| {
            self.optimistic_runtime_selections
                .contains_key(session_id.as_str())
        }) {
            return false;
        }
        if self.agent_turn_pending && state.status == SessionRuntimeSelectionStatus::Preparing {
            return false;
        }
        runtime_status_banner_is_visible(state.status)
    }

    /// Renders the session workbench for whatever view is live.
    ///
    /// `include_composer` is false for a session group pane that is not
    /// focused: the pane shows the same live timeline as the focused one, but
    /// the composer belongs to the focused pane alone, so the input, its
    /// drafts and its suggestions stay untouched.
    /// Builds the transcript's surface: the empty state, the list of turns and
    /// the bottom control.
    ///
    /// Called from [`TimelineSurfaceView`], which owns the element tree. Built
    /// inline in the workbench's own render, every frame the list asked for
    /// rebuilt the workbench, and a workbench notify refreshes the sidebar, the
    /// composer and every group pane.
    pub(in crate::app) fn render_timeline_surface(&mut self, cx: &mut Context<Self>) -> AnyElement {
        // Never mutate `timeline_scroll` inside `TimelineSurfaceView::render()`:
        // `TimelineSurfaceView` is a `.cached()` child mounted beside sibling
        // `timeline_scroll` offset readers (`ScrollbarOverlay` and
        // `TurnPreviewRailView`). Mutating `timeline_scroll` here bumps its
        // `StateVersion` mid-`try_splice_prepaint` in `gpui-fast 0.1.24`,
        // causing splice rollback without clearing `layer.rows.frame`, which
        // corrupts nested `.cached()` `RetainedSubtree` paint ranges and panics
        // in `PaintIndex::shifted` (`retained.rs:442:26`).
        //
        // Deferred height measurements, pending bottom scrolls, and smooth
        // scroll steps are applied strictly outside `TimelineSurfaceView::render`
        // (post-draw `cx.defer`, `window.on_next_frame`,
        // `apply_timeline_events_to_borrowed_view`, and `TimelineView`'s
        // `render_agent_workbench_for`). If any pending state still arrives
        // here unexpectedly, defer it rather than mutating `timeline_scroll`.
        if let Some(session_id) = self.timeline.session_id.clone() {
            let has_pending_surface_sync = self
                .pending_timeline_turn_measurements
                .contains_key(session_id.as_str())
                || !self.timeline_pending_turn_heights.is_empty()
                || self.timeline_scroll_to_latest_pending;
            if has_pending_surface_sync {
                self.schedule_deferred_timeline_surface_flush(session_id.as_str(), true, cx);
            }
        }
        self.sync_timeline_wheel_bridge();
        let strings = self.strings();
        let content_max_width = session_content_max_width(self.ui_state.session.content_width);
        let content_insets = self.session_content_insets();
        let live_session_id = self.timeline.session_id.clone();
        let selected = self.selected_session().cloned();
        let turns = self.conversation_turns_cached();
        if !turns.is_empty() {
            self.timeline_live_row_entrances.absorb_bulk_unseen(
                turns
                    .iter()
                    .flat_map(|turn| turn.process_rows.iter().map(|row| row.id.as_str())),
            );
            if let Some(active_stream) = self.streaming_row_state.as_ref()
                && let Some(row) = turns.last().and_then(|turn| {
                    turn.conclusion_row
                        .as_ref()
                        .filter(|row| row.id == active_stream.row_id)
                        .or_else(|| {
                            turn.process_rows
                                .iter()
                                .rev()
                                .find(|row| row.id == active_stream.row_id)
                        })
                })
                && self.row_is_arriving(row)
            {
                self.timeline_streaming_pacer
                    .sync_committed(row.id.as_str(), row.body.len());
            }
        }
        let rendered_turns = self.conversation_turns_render_cache.clone();
        let rendered_row_sizes = self.timeline_row_sizes.clone();
        let render_entity = cx.weak_entity();
        let rows_hang_from_bottom = self.timeline_rows_hang_from_bottom();
        let timeline_layout_entity = cx.weak_entity();
        let timeline_layout_session_id = self.timeline.session_id.clone();
        let timeline_measure_session_id: Option<SharedString> = self
            .timeline
            .session_id
            .as_ref()
            .map(|session_id| SharedString::from(session_id.as_str()));
        let timeline_render_session_id = self.timeline.session_id.clone();
        let wheel_bridge = self.timeline_wheel_bridge.clone();
        let wheel_scroll = self.timeline_scroll.clone();
        let wheel_entity = cx.weak_entity();
        let wheel_surface_owner = self
            .timeline
            .session_id
            .as_ref()
            .and_then(|sid| self.timeline_surface_views.get(sid.as_str()))
            .map(Entity::entity_id);
        let wheel_primary_timeline_view = self.timeline_view.as_ref().map(Entity::downgrade);
        let timeline_surface = div()
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .on_prepaint(move |bounds, _, cx| {
                let width = f32::from(bounds.size.width);
                if !width.is_finite() || width <= 0.0 {
                    return;
                }
                let Some(entity) = timeline_layout_entity.upgrade() else {
                    return;
                };
                let rounded = width.round();
                let needs_update = {
                    let this = entity.read(cx);
                    let current = match timeline_layout_session_id.as_ref() {
                        Some(session_id) if this.view_session_id.as_ref() != Some(session_id) => {
                            this.session_views
                                .get(session_id.as_str())
                                .and_then(|view| view.timeline_layout_width)
                        }
                        _ => this.timeline_layout_width,
                    };
                    timeline_layout_width_changed(current, Some(rounded))
                };
                if !needs_update {
                    return;
                }
                let session_id = timeline_layout_session_id.clone();
                entity.update(cx, |this, cx| {
                    this.sync_session_view_layout_width(session_id.as_ref(), width, cx);
                });
            })
            .when(turns.is_empty(), |this| {
                this.child(if let Some(at_ms) = live_session_id.as_ref().and_then(|id| self.next_scheduled_message_at(id)) {
                    self.render_scheduled_empty_timeline(at_ms, cx)
                } else if self.agent_loading {
                    skeleton_conversation(content_max_width, strings, cx)
                } else if live_session_id
                    .as_ref()
                    .is_some_and(|id| self.is_side_chat_session_id(id.as_str()))
                {
                    self.render_side_chat_empty_state(cx)
                } else {
                    EmptyState::new()
                        .size_full()
                        .gap_2()
                        .header(
                            EmptyHeader::new()
                                .max_w(px(460.0))
                                .title(
                                    EmptyTitle::new().text_lg().font_semibold().child(
                                        if selected.is_some() {
                                            strings.agent_start_conversation
                                        } else {
                                            strings.agent_select_session
                                        },
                                    ),
                                )
                                .description(
                                    EmptyDescription::new()
                                        .child(strings.agent_timeline_description),
                                ),
                        )
                        .into_any_element()
                })
            })
            .when(!turns.is_empty(), |this| {
                this.child(
                    v_flex()
                        .id("agent-timeline-context")
                        .relative()
                        .size_full()
                        .min_h_0()
                        .min_w_0()
                        .overflow_hidden()
                        .on_scroll({
                            // Route repeated wheel events through the per-session
                            // interior-mutable wheel bridge instead of calling
                            // `VibexWorkbench::update` on every event, so
                            // `gpui-fast` keeps the list's scroll layer composited
                            // throughout the gesture.
                            let scroll_session_id = timeline_render_session_id.clone();
                            let wheel_bridge = wheel_bridge.clone();
                            let wheel_scroll = wheel_scroll.clone();
                            let wheel_entity = wheel_entity.clone();
                            move |event: &ScrollEvent, window, cx| {
                                handle_timeline_wheel_bubble(
                                    &wheel_bridge,
                                    &wheel_scroll,
                                    &wheel_entity,
                                    scroll_session_id.as_ref(),
                                    event,
                                    window,
                                    cx,
                                );
                            }
                        })
                        .child(
                            // The transcript renders through `gpui::list`, not
                            // `v_virtual_list`: only `gpui::list` carries
                            // gpui-fast's list layer, which replays a scrolled
                            // row instead of rebuilding it. `v_virtual_list` is
                            // `gpui_base::VirtualList` and has no layer path at
                            // all, so the transcript composited nothing while it
                            // scrolled. See
                            // `docs/specs/surfaces/timeline-scrolling.md`.
                            gpui::list(
                                self.timeline_scroll.clone(),
                                move |index, window, cx| {
                                    // `gpui::list` hands the row renderer only
                                    // the index, so the owning view is reached
                                    // through the weak entity the shell already
                                    // holds. Layout and prepaint run after the
                                    // render pass, so the borrowed view belongs
                                    // to the focused pane by now. Building this
                                    // pane's rows against it would freeze a
                                    // working pane's conversation and hand its
                                    // rows the other session's expansions and
                                    // caches.
                                    let Some(entity) = render_entity.upgrade() else {
                                        return div().into_any_element();
                                    };
                                    let row_wheel_bridge = wheel_bridge.clone();
                                    let row_wheel_scroll = wheel_scroll.clone();
                                    let row_wheel_entity = wheel_entity.clone();
                                    let row_wheel_primary_timeline_view =
                                        wheel_primary_timeline_view.clone();
                                    let row_scroll_session_id = timeline_render_session_id.clone();
                                    let hover_owner = window.current_view();
                                    motion::with_hover_owner(hover_owner, || {
                                        entity.update(cx, |this, cx| {
                                            this.with_session_view_for_render(
                                                timeline_render_session_id.as_ref(),
                                                |this| {
                                                    let rendered_turns =
                                                        rendered_turns.borrow().clone();
                                                    let turn_count = rendered_turns.len();
                                                    let hangs_from_bottom = rows_hang_from_bottom;
                                                    let Some(turn) = rendered_turns.get(index)
                                                    else {
                                                        return div().into_any_element();
                                                    };
                                                    let Some(row_height) =
                                                        rendered_row_sizes.get(index).map(|row| row.height)
                                                    else {
                                                        return div().into_any_element();
                                                    };
                                                    {
                                                        let measured_height_entity = cx.weak_entity();
                                                        let measured_turn_id = turn.id.clone();
                                                        let measured_session_id =
                                                            timeline_measure_session_id.clone();
                                                        let (
                                                            turn_content,
                                                            used_cached_turn,
                                                            settled_geometry_fingerprint,
                                                        ) = if let Some(cached_turn) =
                                                            this.try_render_settled_timeline_turn_cached(
                                                                turn,
                                                                index,
                                                                turn_count,
                                                                row_height,
                                                                cx,
                                                            )
                                                        {
                                                            (cached_turn, true, None)
                                                        } else {
                                                            this.timeline_painted_markdown_surfaces
                                                                .clear();
                                                            let rendered = this.render_timeline_turn(
                                                                turn,
                                                                index,
                                                                index == 0,
                                                                index + 1 == turn_count,
                                                                window,
                                                                cx,
                                                            );
                                                            let settled_geometry_fingerprint = this
                                                                .finalize_inline_timeline_turn_measurement_candidate(
                                                                    turn,
                                                                    index,
                                                                    turn_count,
                                                                    cx,
                                                                );
                                                            (
                                                                rendered,
                                                                false,
                                                                settled_geometry_fingerprint,
                                                            )
                                                        };
                                                        let lock_row_height = used_cached_turn
                                                            || !timeline_turn_finished(turn)
                                                            || hangs_from_bottom
                                                            || this.timeline_disclosure_animating
                                                            || this.timeline_disclosure_settle_frames
                                                                > 0
                                                            || this
                                                                .timeline_streaming_shrink_candidates
                                                                .contains_key(&turn.id);
                                                        let prepaint_wheel_bridge =
                                                            row_wheel_bridge.clone();
                                                        h_flex()
                                                                // A turn keeps its layout node by id
                                                                // when older history is prepended and
                                                                // every index shifts under it.
                                                                .id(ElementId::Name(
                                                                    format!(
                                                                        "agent-timeline-turn-{}-{}",
                                                                        timeline_render_session_id
                                                                            .as_ref()
                                                                            .map(VibexSessionId::as_str)
                                                                            .unwrap_or("none"),
                                                                        turn.id
                                                                    )
                                                                    .into(),
                                                                ))
                                                                .w_full()
                                                                .when_else(
                                                                    lock_row_height,
                                                                    |row| {
                                                                        row.h(row_height)
                                                                            .overflow_hidden()
                                                                    },
                                                                    |row| row.min_h(row_height),
                                                                )
                                                                .justify_center()
                                                                // `h_flex` defaults to items_center; rows must
                                                                // top-align so estimation slack stays below the
                                                                // content instead of re-centering it.
                                                                .when_else(
                                                                    hangs_from_bottom,
                                                                    |row| row.items_end(),
                                                                    |row| row.items_start(),
                                                                )
                                                                // Intercept discrete mouse-wheel line detents
                                                                // in bubble phase (after nested code/tool
                                                                // scrollers, before `gpui::list`'s instant
                                                                // 60px jump) and glide via the composited
                                                                // scrollbar-offset path.
                                                                .on_scroll(move |event: &ScrollEvent, window, cx| {
                                                                    if try_smooth_discrete_timeline_wheel(
                                                                        &row_wheel_bridge,
                                                                        &row_wheel_scroll,
                                                                        wheel_surface_owner,
                                                                        &row_wheel_primary_timeline_view,
                                                                        &row_wheel_entity,
                                                                        row_scroll_session_id.as_ref(),
                                                                        event,
                                                                        window,
                                                                        cx,
                                                                    ) {
                                                                        cx.stop_propagation();
                                                                    }
                                                                })
                                                                .child(
                                                                    div()
                                                                        .w_full()
                                                                        .min_w_0()
                                                                        .when_some(
                                                                            content_max_width,
                                                                            |this, max_width| {
                                                                                this.max_w(px(max_width))
                                                                            },
                                                                        )
                                                                        .when(!used_cached_turn, |el| {
                                                                            el.on_prepaint(
                                                                                move |bounds, _, cx| {
                                                                                    let measured_height = f32::from(
                                                                                        bounds.size.height,
                                                                                    );
                                                                                    if !measured_height.is_finite()
                                                                                        || measured_height <= 0.0
                                                                                    {
                                                                                        return;
                                                                                    }
                                                                                    let Some(entity) =
                                                                                        measured_height_entity.upgrade()
                                                                                    else {
                                                                                        return;
                                                                                    };
                                                                                    let normalized =
                                                                                        measured_height.ceil().max(72.0);
                                                                                    let already_settled = {
                                                                                        let this = entity.read(cx);
                                                                                        let view = match measured_session_id
                                                                                            .as_deref()
                                                                                        {
                                                                                            Some(session_id)
                                                                                                if this
                                                                                                    .timeline
                                                                                                    .session_id
                                                                                                    .as_ref()
                                                                                                    .map(VibexSessionId::as_str)
                                                                                                    != Some(session_id) =>
                                                                                            {
                                                                                                this.session_views
                                                                                                    .get(session_id)
                                                                                            }
                                                                                            _ => Some(&this.view),
                                                                                        };
                                                                                        let has_pending = measured_session_id
                                                                                            .as_deref()
                                                                                            .is_some_and(|sid| {
                                                                                                this.pending_timeline_turn_measurements
                                                                                                    .get(sid)
                                                                                                    .is_some_and(|m| {
                                                                                                        m.contains_key(&index)
                                                                                                    })
                                                                                            });
                                                                                        !has_pending
                                                                                            && view.is_some_and(|view| {
                                                                                                let geometry_settled = settled_geometry_fingerprint
                                                                                                    .is_none_or(|expected| {
                                                                                                        view.timeline_settled_turn_measured_fingerprints
                                                                                                            .get(&measured_turn_id)
                                                                                                            == Some(&expected)
                                                                                                    });
                                                                                                geometry_settled
                                                                                                    && (view.timeline_follow.following_bottom
                                                                                                        || view.streaming_row_state
                                                                                                            .as_ref()
                                                                                                            .is_none_or(|state| {
                                                                                                                state.turn_id
                                                                                                                    != measured_turn_id
                                                                                                            }))
                                                                                                    && !view
                                                                                                        .timeline_streaming_shrink_candidates
                                                                                                        .contains_key(
                                                                                                            &measured_turn_id,
                                                                                                        )
                                                                                                    && view
                                                                                                        .timeline_measured_turn_heights
                                                                                                        .get(&measured_turn_id)
                                                                                                        .is_some_and(|&prev| {
                                                                                                            (prev - normalized)
                                                                                                                .abs()
                                                                                                                < 1.0
                                                                                                        })
                                                                                                    && view
                                                                                                        .timeline_row_sizes
                                                                                                        .get(index)
                                                                                                        .is_some_and(|row| {
                                                                                                            (f32::from(row.height)
                                                                                                                - normalized)
                                                                                                                .abs()
                                                                                                                < 1.0
                                                                                                        })
                                                                                            })
                                                                                    };
                                                                                    if already_settled {
                                                                                        return;
                                                                                    }
                                                                                    // A settled turn painted at natural height
                                                                                    // already gave `gpui::list` its exact extent on
                                                                                    // frame 0. Park its height in the wheel bridge
                                                                                    // during an active scroll gesture so we never
                                                                                    // write to `VibexWorkbench` mid-scroll or bust
                                                                                    // scroll-layer compositing; scroll idle drains
                                                                                    // the parked batch in one pass.
                                                                                    if !lock_row_height
                                                                                        && let Some(geometry_fingerprint) =
                                                                                            settled_geometry_fingerprint
                                                                                        && prepaint_wheel_bridge
                                                                                            .borrow()
                                                                                            .is_scrolling()
                                                                                    {
                                                                                        prepaint_wheel_bridge
                                                                                            .borrow_mut()
                                                                                            .parked_measurements
                                                                                            .insert(
                                                                                                index,
                                                                                                crate::timeline_motion::ParkedTimelineTurnMeasurement {
                                                                                                    turn_id: measured_turn_id
                                                                                                        .clone(),
                                                                                                    measured_height,
                                                                                                    settled_geometry_fingerprint:
                                                                                                        geometry_fingerprint,
                                                                                                },
                                                                                            );
                                                                                        return;
                                                                                    }
                                                                                    let session_id =
                                                                                        measured_session_id
                                                                                            .clone();
                                                                                    entity.update(
                                                                                        cx,
                                                                                        |this, cx| {
                                                                                            this.defer_timeline_turn_height(
                                                                                                session_id.as_deref(),
                                                                                                index,
                                                                                                measured_turn_id.clone(),
                                                                                                measured_height,
                                                                                                settled_geometry_fingerprint,
                                                                                                cx,
                                                                                            )
                                                                                        },
                                                                                    );
                                                                                },
                                                                            )
                                                                        })
                                                                        .child(turn_content),
                                                                )
                                                                .into_any_element()
                                                    }
                                                },
                                            )
                                        })
                                    })
                                },
                            )
                            .size_full()
                            .px(px(content_insets.horizontal))
                            .py_4()
                            .gap_0(),
                        )
                        .child(render_timeline_top_fade_veil(cx.theme().background))
                        .child(crate::timeline_motion::render_timeline_bottom_fade_veil(
                            cx.theme().background,
                        ))
                        .context_menu({
                            let menu_entity = cx.weak_entity();
                            move |menu, _, cx| {
                                let Some(entity) = menu_entity.upgrade() else {
                                    return menu;
                                };
                                entity.update(cx, |this, _| {
                                    this.build_timeline_context_menu(menu, menu_entity.clone())
                                })
                            }
                        }),
                )
            });
        timeline_surface.into_any_element()
    }

    pub(in crate::app) fn render_agent_workbench_for(
        &mut self,
        include_composer: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // Sample this view's frame cadence before the pass adds to it: a live
        // label's repeating sweep is only worth its frames while the timeline
        // is drawing on time. See [`timeline_activity::LiveLabelFrameGate`].
        self.live_label_frame_gate
            .observe(cx.background_executor().now(), window.refresh_interval(cx));
        self.timeline_wheel_bridge.borrow_mut().host_view = Some(window.current_view());
        #[cfg(test)]
        {
            self.markdown_surfaces_built = 0;
        }
        if include_composer {
            // Elicitation forms are keyed by request id and owned by the session
            // that asked the question, so the focused view only settles its own
            // requests here; the answers being typed into another session's form
            // are deliberately out of its reach.
            self.prune_elicitation_forms(cx);
        }
        // Replay the row heights prepaint measured for *this* session before the
        // extent is rebuilt, so a pane's own measurements land in its own view.
        // Prepaint cannot apply them itself: by then the whole tree is built and
        // the borrowed view belongs to whichever pane released last, so a split
        // would write every pane's heights into one view and re-trigger a full
        // size rebuild on every frame.
        self.flush_deferred_timeline_turn_heights(cx);
        self.apply_pending_timeline_row_heights();
        // The reader's place is sampled before this frame lays anything out, so
        // an extent that shrinks under them has the row they were reading to
        // come back to. Reading it costs one borrow of the list's anchor.
        //
        // Not while a restore is pending: that restore was captured before the
        // window it belongs to was replaced, and sampling again here would
        // overwrite it with the position the replacement already produced.
        if !self.timeline_scroll_anchor_pending && !self.timeline_scroll_to_latest_pending {
            self.capture_timeline_scroll_anchor();
        }
        let disclosure_was_settling = self.timeline_disclosure_settle_frames > 0;
        self.timeline_disclosure_settle_frames = if self.timeline_disclosure_animating {
            AGENT_TIMELINE_DISCLOSURE_SETTLE_FRAMES
        } else {
            self.timeline_disclosure_settle_frames.saturating_sub(1)
        };
        let disclosure_landed =
            disclosure_was_settling && self.timeline_disclosure_settle_frames == 0;
        self.timeline_disclosure_animating = false;
        if self.timeline_disclosure_settle_frames > 0 {
            self.timeline_smooth_scroll.cancel();
            // The spring asks for no frame once it stops, and the settling that
            // follows is only seen by the renders after that.
            window.request_animation_frame();
        }
        // The list inset and activity columns share the window's rem scale.
        // Resolved heights from another scale cannot seed this layout.
        if self.timeline_list_padding_top_px != f32::from(window.rem_size()) {
            self.capture_timeline_scroll_anchor();
            self.invalidate_timeline_layout_measurements();
        }
        self.timeline_list_padding_top_px = f32::from(window.rem_size());
        let turns = self.conversation_turns_cached();
        if timeline_virtual_rows_need_rebuild(turns.len(), self.timeline_row_sizes.len()) {
            self.rebuild_timeline_sizes();
        }
        if disclosure_landed {
            self.resume_timeline_follow_after_disclosure();
            if let Some(session_id) = self.timeline.session_id.as_ref()
                && let Some(surface_view) = self.timeline_surface_views.get(session_id.as_str())
            {
                surface_view.update(cx, |_, cx| cx.notify());
            }
        }
        // Resolve a pending bottom scroll only after the row extent is rebuilt:
        // an invalidated size table would otherwise swallow the request because
        // `scroll_timeline_to_latest` skips an empty table.
        self.apply_pending_timeline_scroll();
        // The list lays out the rows it was told about, so the table and its
        // count have to agree before the element is built.
        self.sync_timeline_list_rows();
        // An anchor is applied *after* the sync, unlike the bottom scroll: a
        // count change resets the list, and a reset drops the anchor the restore
        // is about to set. Applying it first left the reader at row zero with
        // nothing pending to correct it.
        self.apply_pending_timeline_anchor();
        self.hold_the_live_edge_anchor();
        // After the anchor, because restoring one can leave the offset past the
        // end of a document that has not been measured yet; before the trace, so
        // a correction this frame is named by it.
        self.keep_the_reader_out_of_the_clamp();
        // Traced after the moves above, so the frame that moved the transcript
        // is the frame the trace names.
        self.trace_timeline_scroll();
        self.prefetch_older_timeline_if_needed(cx);
        self.request_expanded_timeline_details(cx);
        let turns_summary = self.conversation_turns_summary;
        self.sync_timeline_duration_tick(turns_summary.has_incomplete_turn, cx);
        // The row renderer runs inside the list's own layout borrow, so nothing
        // it does may read the list's state. The one decision a row makes about
        // the scroll position is whether the turn hangs from the bottom edge,
        // and that is resolved before the element is built.
        self.resolve_timeline_rows_hang_from_bottom();
        // Both are taken here, outside the list's layout: the reveal runs inside
        // the list's prepaint and cannot read either of them there.
        // A viewport that shrank because the composer grew is not a reason to
        // move the conversation: tail mode would re-pin the end and lift the
        // content by the composer's own height. Pausing keeps the reader's rows
        // where they are; the tail resumes when they return to the bottom.
        let viewport = self.timeline_scroll.viewport_bounds();
        if self.timeline_follow.following_bottom
            && viewport.size.height != self.timeline_viewport.size.height
        {
            self.timeline_smooth_scroll.cancel();
            if self.timeline_scroll.is_following_tail() {
                self.timeline_scroll.pause_following_tail();
            }
        }
        self.timeline_viewport = viewport;
        self.apply_pending_timeline_reveal();
        let _ = self.step_timeline_smooth_scroll(cx);
        let content_max_width = session_content_max_width(self.ui_state.session.content_width);
        // The same insets keep the timeline, the composer and the banners
        // between them on one spine: the pane's gutter, widened on both sides
        // when the preview rail is pinned inside the left one.
        let content_insets = self.session_content_insets();
        // The live view owns the session, not the selection: a group pane
        // renders another session's runtime controls while the selection still
        // names the focused pane.
        let live_session_id = self.timeline.session_id.clone();
        // The banner, its dismissal and the frame after a click all read one
        // answer: the request is still unresolved, unacknowledged, and the
        // session can still be parked on it. A card nobody can answer — an
        // interrupt that cancelled the callback, a session that settled — never
        // reaches the banner, so closing it records a request that is already
        // gone instead of one that came back on the next frame.
        let pending_permission = turns_summary.has_pending_permission
            && self.permission_alert_is_pending(live_session_id.as_ref());
        self.sync_timeline_bottom_control(
            self.timeline_scroll.max_offset_for_scrollbar().y > px(0.0),
            cx,
        );
        self.sync_timeline_wheel_bridge();
        let locked_width = include_composer
            .then_some(self.timeline_dock_locked_width)
            .flatten();
        let timeline_bottom_control_visible = self.timeline_bottom_control.visible;
        let timeline_bottom_control_mounted = self.timeline_bottom_control.mounted;
        // The rail is the pane's reading lane, not the conversation viewport's.
        // Every composer extension (plan, queue, goal) resizes the viewport
        // from below, and a rail anchored to it slid a tick up under the
        // reader's eye whenever one of them opened. A group pane builds its own
        // rail over its own composer instead.
        let turn_preview_rail = if include_composer {
            self.render_session_pane_rail(cx)
        } else {
            None
        };
        let timeline_surface = div()
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .when(!turns.is_empty(), |this| {
                this.capture_any_mouse_down(cx.listener({
                    let scroll_session_id = live_session_id.clone();
                    move |this, event: &MouseDownEvent, _, cx| {
                        this.with_session_view_for_render(scroll_session_id.as_ref(), |this| {
                            this.begin_timeline_scrollbar_interaction(event, cx)
                        });
                    }
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener({
                        let scroll_session_id = live_session_id.clone();
                        move |this, _, _, cx| {
                            this.with_session_view_for_render(scroll_session_id.as_ref(), |this| {
                                this.finish_timeline_scrollbar_interaction(cx)
                            });
                        }
                    }),
                )
                .on_mouse_up_out(
                    MouseButton::Left,
                    cx.listener({
                        let scroll_session_id = live_session_id.clone();
                        move |this, _, _, cx| {
                            this.with_session_view_for_render(scroll_session_id.as_ref(), |this| {
                                this.finish_timeline_scrollbar_interaction(cx)
                            });
                        }
                    }),
                )
            })
            .child(
                match locked_width.map(|lock| lock.align) {
                    Some(TimelineDockLockAlign::Start) => h_flex().justify_start(),
                    Some(TimelineDockLockAlign::End) => h_flex().justify_end(),
                    _ => h_flex().justify_center(),
                }
                .size_full()
                .min_h_0()
                .min_w_0()
                .overflow_hidden()
                .child(
                    div()
                        .h_full()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .overflow_hidden()
                        .when_else(
                            locked_width.is_some(),
                            |el| {
                                el.w(px(locked_width.map(|lock| lock.width).unwrap_or_default()))
                                    .flex_none()
                            },
                            |el| el.flex_1().min_w_0(),
                        )
                        .child(
                            self.ensure_timeline_surface_view(live_session_id.as_ref(), cx)
                                .cached(StyleRefinement::default().size_full()),
                        ),
                ),
            )
            // Keep the scrollbar overlay outside `TimelineSurfaceView` so
            // `Scrollbar`'s scroll-offset reads never land in
            // `TimelineSurfaceView`'s retained dependencies; `gpui-fast`'s
            // `splice_cached` can then splice nested shimmer/spinner ticks
            // inside turns without rebuilding `gpui::list`.
            .when(!turns.is_empty(), |this| {
                this.child(crate::gpui_ext::pinned_scrollbar_overlay(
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
                    &self.timeline_scroll,
                    ScrollbarAxis::Vertical,
                    window,
                    cx,
                ))
            })
            .into_any_element();
        let runtime_controls = self.render_runtime_controls(live_session_id.as_ref(), cx);
        let conversation_find = include_composer
            .then(|| self.render_conversation_find(cx))
            .flatten();
        // Terminal mode routes its own near-fullscreen expansion through the
        // same timeline-collapse path as the input composer's expanded state.
        let composer_fullscreen = if self.composer_terminal_mode {
            self.composer_terminal_expanded
        } else {
            self.composer_expanded
        };
        let composer = include_composer.then(|| {
            let composer_view = self
                .ensure_composer_view(live_session_id.as_ref(), true, false, cx)
                .into_any_element();
            if composer_fullscreen {
                composer_view
            } else {
                match locked_width.map(|lock| lock.align) {
                    Some(TimelineDockLockAlign::Start) => h_flex().justify_start(),
                    Some(TimelineDockLockAlign::End) => h_flex().justify_end(),
                    _ => h_flex().justify_center(),
                }
                .w_full()
                .min_w_0()
                .flex_none()
                .child(
                    div()
                        .when_else(
                            locked_width.is_some(),
                            |el| {
                                el.w(px(locked_width.map(|lock| lock.width).unwrap_or_default()))
                                    .flex_none()
                            },
                            |el| el.flex_1().min_w_0(),
                        )
                        .child(composer_view),
                )
                .into_any_element()
            }
        });
        // The follow-the-agent affordance floats over the timeline instead of
        // occupying a row above the composer. A reserved row shortened the
        // timeline viewport by its full height, so the band it painted hid the
        // last timeline row; now only the button's own rect covers content.
        let timeline_bottom_control = if timeline_bottom_control_mounted && !composer_fullscreen {
            let button = Button::new("follow-agent-bottom").small().primary();
            let button = if self.timeline_follow.unread_count > 0 {
                button.label(match self.resolved_locale() {
                    locale::ResolvedLocale::En => {
                        format!("{} new", self.timeline_follow.unread_count)
                    }
                    locale::ResolvedLocale::ZhCn => {
                        format!("{} 条新消息", self.timeline_follow.unread_count)
                    }
                    locale::ResolvedLocale::ZhTw => {
                        format!("{} 條新訊息", self.timeline_follow.unread_count)
                    }
                    _ => {
                        format!("{} new", self.timeline_follow.unread_count)
                    }
                })
            } else {
                button
                    .icon(Icon::new(IconName::ArrowDown).size(px(14.0)))
                    .tooltip(match self.resolved_locale() {
                        locale::ResolvedLocale::En => "Scroll to conversation bottom",
                        locale::ResolvedLocale::ZhCn => "滚动到会话底部",
                        locale::ResolvedLocale::ZhTw => "捲動到會話底部",
                        _ => "Scroll to conversation bottom",
                    })
            };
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
                        .on_click(cx.listener({
                            let follow_session_id = live_session_id.clone();
                            move |this, _, _, cx| {
                                this.with_session_view_for_render(
                                    follow_session_id.as_ref(),
                                    |this| {
                                        this.request_timeline_smooth_jump_to_latest();
                                    },
                                );
                                cx.notify();
                            }
                        })),
                );
            Some(if self.ui_state.appearance.reduced_motion {
                control.into_any_element()
            } else if timeline_bottom_control_visible {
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
            })
        } else {
            None
        };
        let pinned_ui_strip = self.render_pinned_ui_surfaces_strip(cx);
        self.last_timeline_shell_passthrough_safe = include_composer
            && !turns.is_empty()
            && !composer_fullscreen
            && !pending_permission
            && pinned_ui_strip.is_none()
            && conversation_find.is_none()
            && self.timeline_disclosure_settle_frames == 0
            && !self.runtime_controls_banner_visible(live_session_id.as_ref());
        v_flex()
            .id("agent-workbench")
            .size_full()
            .min_h_0()
            .min_w_0()
            .justify_end()
            .overflow_hidden()
            // In FloatingSheets mode, the enclosing Sheet card owns the glass
            // surface fill; painting a second background layer here would
            // double-composite over a wallpaper and smother translucency.
            .when(!self.is_floating_sheets_style(), |this| {
                this.bg(cx.theme().background)
            })
            .child(
                v_flex()
                    .relative()
                    .when(!composer_fullscreen, |this| this.flex_1())
                    .when(composer_fullscreen, |this| this.h_0().flex_none())
                    .min_h_0()
                    .min_w_0()
                    .overflow_hidden()
                    .when_some(pinned_ui_strip, |this, strip| this.child(strip))
                    .child(runtime_controls)
                    .when(pending_permission, |this| {
                        // Tauri parity: "Permission waiting for review" alert above the timeline.
                        // The alert doubles as the jump affordance: the request
                        // it names can sit anywhere in a long conversation, so
                        // clicking the body scrolls its card into view.
                        this.child(
                            h_flex()
                                .w_full()
                                .flex_none()
                                .justify_center()
                                .px(px(content_insets.horizontal))
                                .pt_2()
                                .child(
                                    h_flex()
                                        .id("permission-alert")
                                        .w_full()
                                        .when_some(content_max_width, |this, max_width| {
                                            this.max_w(px(max_width))
                                        })
                                        .min_h(px(44.0))
                                        .items_start()
                                        .gap_2()
                                        .rounded_lg()
                                        .border_1()
                                        .border_color(cx.theme().warning.opacity(0.45))
                                        .bg(cx.theme().warning.opacity(0.08))
                                        .px_3()
                                        .py_2()
                                        .cursor_pointer()
                                        .hover(|style| {
                                            style.bg(cx.theme().warning.opacity(0.14))
                                        })
                                        .on_click(cx.listener({
                                            let alert_session_id = live_session_id.clone();
                                            move |this, _, _, cx| {
                                                this.with_session_view_for_render(
                                                    alert_session_id.as_ref(),
                                                    |this| this.reveal_pending_permission_card(cx),
                                                );
                                            }
                                        }))
                                        .child(
                                            Icon::default()
                                                .path("icons/vibex/shield-alert.svg")
                                                .size(px(16.0))
                                                .text_color(cx.theme().warning),
                                        )
                                        .child(
                                            v_flex()
                                                .min_w_0()
                                                .flex_1()
                                                .child(
                                                    div().text_sm().font_medium().child(
                                                        locale::text(
                                                            "Permission waiting for review",
                                                            "权限等待审核",
                                                            "權限等待審核",
                                                        ),
                                                    ),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(cx.theme().muted_foreground)
                                                        .child(locale::text(
                                                            "Review the requested action in the timeline card before the Agent continues.",
                                                            "在 Agent 继续前，先查看时间线卡片中的请求操作。",
                                                            "在 Agent 繼續前，先查看時間線卡片中的請求操作。",
                                                        )),
                                                ),
                                        )
                                        .child(
                                            // Closing only puts the alert away;
                                            // the request stays pending, so the
                                            // sidebar is refreshed against the
                                            // session's latest state rather than
                                            // being told the request is gone.
                                            Button::new("permission-alert-dismiss")
                                                .xsmall()
                                                .ghost()
                                                .compact()
                                                .size(px(20.0))
                                                .icon(IconName::Close)
                                                .tooltip(locale::text(
                                                    "Dismiss",
                                                    "关闭",
                                                    "關閉",
                                                ))
                                                .on_click(cx.listener({
                                                    let dismiss_session_id =
                                                        live_session_id.clone();
                                                    move |this, _, _, cx| {
                                                        cx.stop_propagation();
                                                        this.with_session_view_for_render(
                                                            dismiss_session_id.as_ref(),
                                                            |this| {
                                                                this.dismiss_pending_permission_alert(
                                                                    cx,
                                                                );
                                                            },
                                                        );
                                                    }
                                                })),
                                        ),
                                ),
                        )
                    })
                    .child(timeline_surface)
                    .when_some(timeline_bottom_control, |this, control| this.child(control)),
            )
            .when_some(conversation_find, |this, find| this.child(find))
            .when_some(composer, |this, composer| this.child(composer))
            .when_some(turn_preview_rail, |this, rail| this.child(rail))
            .into_any_element()
    }

    /// The turn preview rail for the pane this view is laying out.
    ///
    /// The rail's lane is the session page, not the conversation viewport the
    /// page lays out above its composer: the composer's extension stack (plan,
    /// queue, goal) changes how much room the timeline has, and a reading aid
    /// that moved with it would slide out from under the pointer every time the
    /// user opened one. The rail is built here rather than inside
    /// [`Self::render_agent_workbench_for`] so a pane adds it over its own
    /// composer, wherever that composer is mounted.
    pub(in crate::app) fn render_session_pane_rail(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.ui_state.session.turn_preview_rail {
            return None;
        }
        let session_id = self.timeline.session_id.clone();
        let view = self.ensure_turn_preview_rail_view(session_id.as_ref(), cx);
        // Keep `TurnPreviewRailView` as a regular (non-cached) retained view
        // mounted inside an unclipped absolute strip so the hovered preview
        // card (which overhangs to the right of the rail) paints and hit-tests
        // natively without clipping or blocking the transcript.
        Some(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left_0()
                .w(px(AGENT_TURN_PREVIEW_RAIL_WIDTH))
                .child(view)
                .into_any_element(),
        )
    }

    pub(in crate::app) fn render_session_pane_rail_content(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.ui_state.session.turn_preview_rail {
            return None;
        }
        let turns = self.conversation_turns_cached();
        let loaded_turns = turns
            .iter()
            .any(|turn| agent_turn_preview_rail_numbers_turn(turn));
        // The index is what makes the rail the conversation's map rather than
        // the window's. It is asked for here because this is the first frame
        // that needs it; the read itself runs off the frame.
        self.sync_rail_turn_index(cx);
        let index = self
            .rail_turn_index
            .clone()
            .filter(|index| self.timeline.session_id.as_ref() == Some(&index.session_id));
        if !loaded_turns && index.as_ref().is_none_or(|index| index.entries.is_empty()) {
            return None;
        }
        let pinned = self.session_content_insets().rail_pinned;
        Some(self.render_agent_turn_preview_rail(index.as_deref(), turns.as_slice(), pinned, cx))
    }

    /// Keeps the rail's turn index in step with the session on screen.
    ///
    /// The index is read once per session and refreshed by one page once the
    /// window shows a turn newer than the index covers. Both the text cache and
    /// a pending jump describe one session's turns, so a switch drops them
    /// rather than letting a sequence from another conversation resolve.
    pub(in crate::app) fn sync_rail_turn_index(&mut self, cx: &mut Context<Self>) {
        if !self.ui_state.session.turn_preview_rail {
            return;
        }
        let Some(session_id) = self.timeline.session_id.clone() else {
            return;
        };
        if self
            .rail_turn_index
            .as_ref()
            .is_some_and(|index| index.session_id != session_id)
        {
            self.reset_rail_turn_index();
        }
        if self.rail_turn_index_loading
            || self
                .rail_turn_index_failed
                .as_ref()
                .is_some_and(|failed| failed == &session_id)
        {
            return;
        }
        let newest_loaded = self
            .conversation_turns_cached()
            .iter()
            .rev()
            .find_map(|turn| turn.user_row.as_ref().map(|row| row.first_sequence));
        if self.rail_turn_index.is_none() {
            self.load_rail_turn_index(session_id, false, cx);
            return;
        }
        let stale = self.rail_turn_index.as_ref().is_some_and(|index| {
            newest_loaded.is_some_and(|sequence| {
                index
                    .newest_sequence()
                    .is_none_or(|newest| newest < sequence)
            })
        });
        if stale {
            self.load_rail_turn_index(session_id, true, cx);
        }
    }

    /// Drops what only describes the session that was on screen.
    pub(in crate::app) fn reset_rail_turn_index(&mut self) {
        self.rail_turn_index = None;
        self.rail_turn_index_loading = false;
        self.rail_turn_index_failed = None;
        self.rail_turn_preview_text.clear();
        self.rail_turn_preview_in_flight.clear();
        self.pending_rail_turn_jump = None;
    }

    /// Reads the session's turn index, or its newest page for a refresh.
    ///
    /// A cold read walks pages until the conversation is covered or the read
    /// budget is spent; a refresh reads one page, because only turns above the
    /// last one the index holds can be missing. A failed read leaves the rail on
    /// what it already had: the index is an aid, and a conversation must still
    /// render without one.
    pub(in crate::app) fn load_rail_turn_index(
        &mut self,
        session_id: VibexSessionId,
        refresh_only: bool,
        cx: &mut Context<Self>,
    ) {
        let runtime = self.local_authority();
        let backend = self.backend.clone();
        if runtime.is_none() && backend.is_none() {
            return;
        }
        let request_session_id = session_id.clone();
        self.rail_turn_index_loading = true;
        let page_budget = if refresh_only {
            1
        } else {
            AGENT_TURN_INDEX_MAX_PAGES
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let mut pages = Vec::new();
            let mut before_sequence = None;
            let mut has_older = true;
            while has_older && pages.len() < page_budget {
                let request = vibex_core::FetchTurnIndexRequest {
                    session_id: request_session_id.clone(),
                    before_sequence,
                    limit: AGENT_TURN_INDEX_PAGE_TURNS,
                };
                let page = match runtime.clone() {
                    Some(runtime) => runtime.agent().fetch_turn_index(request).await,
                    None => {
                        let Some(backend) = backend.clone() else {
                            return Err(vibex_core::VibexError::storage(
                                "timeline_authority_missing",
                                "no Agent authority is available to read the turn index",
                            ));
                        };
                        backend
                            .agent()
                            .fetch_turn_index(request)
                            .await
                            .map_err(|error| {
                                vibex_core::VibexError::storage(error.code, error.message)
                            })
                    }
                }?;
                if page.session_id != request_session_id {
                    return Err(vibex_core::VibexError::storage(
                        "turn_index_session_mismatch",
                        "the turn index belongs to another session",
                    ));
                }
                has_older = page.has_older;
                before_sequence = page.entries.first().map(|entry| entry.sequence);
                pages.push(page);
                if refresh_only || before_sequence.is_none() {
                    break;
                }
            }
            // Pages arrive newest first; the conversation does not.
            let total_turns = pages.first().map_or(0, |page| page.total_turns);
            let mut combined = vibex_core::TimelineTurnIndex {
                session_id: request_session_id,
                entries: Vec::new(),
                has_older,
                total_turns,
            };
            for page in pages.into_iter().rev() {
                combined.entries.extend(page.entries);
            }
            Ok(combined)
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
                    let has_view = this.view_session_id.as_ref() == Some(&session_id)
                        || this.session_views.contains_key(session_id.as_str());
                    if !has_view {
                        return;
                    }
                    let updated = this.with_session_view_for_render(Some(&session_id), |this| {
                        this.rail_turn_index_loading = false;
                        if this.timeline.session_id.as_ref() != Some(&session_id) {
                            return false;
                        }
                        // A read that failed leaves the rail on what it has and
                        // stops it from asking again this session: the authority
                        // that refused once will refuse every frame.
                        let Ok(page) = outcome else {
                            this.rail_turn_index_failed = Some(session_id.clone());
                            return false;
                        };
                        let previous = this.rail_turn_index.clone();
                        let mut index = this
                            .rail_turn_index
                            .take()
                            .map(Rc::unwrap_or_clone)
                            .unwrap_or_else(|| RailTurnIndex {
                                session_id: session_id.clone(),
                                entries: Vec::new(),
                                total_turns: 0,
                            });
                        index.merge_page(page);
                        let changed = previous.as_ref().is_none_or(|prev| {
                            prev.total_turns != index.total_turns || prev.entries != index.entries
                        });
                        this.rail_turn_index = Some(Rc::new(index));
                        changed
                    });
                    if updated {
                        this.notify_turn_preview_rail_view_for(Some(&session_id), cx);
                    }
                });
            },
        )
        .detach();
    }

    /// Reads the prompt behind a rail card whose turn the window does not hold.
    ///
    /// The index carries one line per turn, which is enough to aim with and not
    /// enough to read. This is the same detail-on-demand trade the timeline
    /// makes for tool output: the body arrives when a pointer asks for it.
    pub(in crate::app) fn request_rail_turn_preview_text(
        &mut self,
        sequence: i64,
        cx: &mut Context<Self>,
    ) {
        if self.rail_turn_preview_text.contains_key(&sequence)
            || !self.rail_turn_preview_in_flight.insert(sequence)
        {
            return;
        }
        let Some(session_id) = self.timeline.session_id.clone() else {
            self.rail_turn_preview_in_flight.remove(&sequence);
            return;
        };
        let request = vibex_core::FetchTimelineItemRequest {
            session_id: session_id.clone(),
            sequence,
            include_full_detail: false,
        };
        let runtime = self.local_authority();
        let backend = self.backend.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            match runtime {
                Some(runtime) => runtime.agent().fetch_timeline_item(request).await,
                None => {
                    let Some(backend) = backend else {
                        return Err(vibex_core::VibexError::storage(
                            "timeline_authority_missing",
                            "no Agent authority is available to read a turn preview",
                        ));
                    };
                    backend
                        .agent()
                        .fetch_timeline_item(request)
                        .await
                        .map_err(|error| vibex_core::VibexError::storage(error.code, error.message))
                }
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
                    let has_view = this.view_session_id.as_ref() == Some(&session_id)
                        || this.session_views.contains_key(session_id.as_str());
                    if !has_view {
                        return;
                    }
                    let updated = this.with_session_view_for_render(Some(&session_id), |this| {
                        this.rail_turn_preview_in_flight.remove(&sequence);
                        if this.timeline.session_id.as_ref() != Some(&session_id) {
                            return false;
                        }
                        let Ok(item) = outcome else {
                            return false;
                        };
                        let vibex_core::TimelinePayload::UserMessage(payload) = &item.payload
                        else {
                            return false;
                        };
                        if this.rail_turn_preview_text.len() >= AGENT_RAIL_PREVIEW_TEXT_CACHE {
                            this.rail_turn_preview_text.clear();
                        }
                        this.rail_turn_preview_text.insert(
                            sequence,
                            vibex_core::user_message_display_text(
                                &payload.text,
                                &payload.attachments,
                            ),
                        );
                        true
                    });
                    if updated {
                        this.notify_turn_preview_rail_view_for(Some(&session_id), cx);
                    }
                });
            },
        )
        .detach();
    }

    /// Activates a rail slot: scrolls to the turn, or pages history to it.
    ///
    /// A window holds a bounded number of turns, so a slot for a turn above it
    /// has nothing to scroll to yet. The rail still answers: the window walks
    /// back a page at a time until the turn it was asked for is in the
    /// projection, then scrolls to it. Reading forward from there is the same
    /// scroll the reader would have made.
    pub(in crate::app) fn activate_rail_turn(&mut self, sequence: i64, cx: &mut Context<Self>) {
        self.timeline_scroll_wheel_idle_task = None;
        self.timeline_follow.set_following_bottom(false);
        self.timeline_scroll_to_latest_pending = false;
        self.timeline_scroll_anchor_pending = false;
        if self.scroll_to_rail_turn(sequence) {
            self.pending_rail_turn_jump = None;
            cx.notify();
            return;
        }
        let Some(session_id) = self.timeline.session_id.clone() else {
            return;
        };
        self.pending_rail_turn_jump = Some(RailTurnJump {
            session_id,
            sequence,
            steps: 0,
        });
        self.advance_rail_turn_jump(cx);
    }

    /// Scrolls the timeline to the turn a rail slot names, when it is loaded.
    pub(in crate::app) fn scroll_to_rail_turn(&mut self, sequence: i64) -> bool {
        let turns = self.conversation_turns_cached();
        let Some(turn_index) = turns.iter().position(|turn| {
            turn.user_row
                .as_ref()
                .is_some_and(|row| row.first_sequence == sequence)
        }) else {
            return false;
        };
        self.timeline_scroll.scroll_to_reveal_item(turn_index);
        true
    }

    /// Moves a pending rail jump one page closer.
    ///
    /// Returns whether the jump landed. A page already travelling is left to
    /// finish — its completion calls back here — and a target the store cannot
    /// produce ends the chase instead of reading forever.
    pub(in crate::app) fn advance_rail_turn_jump(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(jump) = self.pending_rail_turn_jump.as_ref() else {
            return false;
        };
        let session_id = jump.session_id.clone();
        let sequence = jump.sequence;
        let steps = jump.steps;
        if self.timeline.session_id.as_ref() != Some(&session_id) {
            self.pending_rail_turn_jump = None;
            return false;
        }
        if self.scroll_to_rail_turn(sequence) {
            self.pending_rail_turn_jump = None;
            self.timeline_scroll_anchor_pending = false;
            cx.notify();
            return true;
        }
        if self.timeline_older_in_flight > 0
            || self.agent_loading
            || self.timeline_load_updates.upgrade().is_some()
        {
            return false;
        }
        if steps >= AGENT_RAIL_TURN_JUMP_MAX_STEPS || !self.timeline_has_older {
            self.pending_rail_turn_jump = None;
            return false;
        }
        let Some(before_sequence) = self.timeline.items.first().map(|item| item.sequence) else {
            self.pending_rail_turn_jump = None;
            return false;
        };
        // The index knows how many turns sit between the window's oldest and
        // the one that was clicked, so a near jump reads a short page and a far
        // one reads the largest page the store will serve.
        let turns = {
            let loaded_turns = self.conversation_turns_cached();
            let oldest_loaded = loaded_turns
                .iter()
                .find_map(|turn| turn.user_row.as_ref().map(|row| row.first_sequence));
            oldest_loaded
                .and_then(|oldest| {
                    let index = self.rail_turn_index.as_ref()?;
                    let target = index
                        .entries
                        .partition_point(|entry| entry.sequence < sequence);
                    let window = index
                        .entries
                        .partition_point(|entry| entry.sequence < oldest);
                    Some(window.saturating_sub(target) as u32 + 1)
                })
                .unwrap_or(AGENT_RAIL_TURN_JUMP_TURNS)
                .clamp(1, AGENT_RAIL_TURN_JUMP_TURNS)
        };
        let generation = self.session_generation;
        if !self.load_older_agent_timeline(session_id, before_sequence, generation, turns, cx) {
            self.pending_rail_turn_jump = None;
            return false;
        }
        self.timeline_older_in_flight += 1;
        if let Some(jump) = self.pending_rail_turn_jump.as_mut() {
            jump.steps += 1;
        }
        false
    }

    pub(in crate::app) fn render_runtime_controls(
        &mut self,
        session_id: Option<&VibexSessionId>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(state) = self.runtime_selection.clone() else {
            return div().into_any_element();
        };
        if session_id.is_some_and(|session_id| {
            self.optimistic_runtime_selections
                .contains_key(session_id.as_str())
        }) {
            return div().into_any_element();
        }
        // A pending turn hides the transient "preparing" row, which only
        // lasts until the switch can start. It must not hide the "waiting for
        // this work" row: that row is the one the reader needs while the turn
        // is still running, because cancelling the switch is what ends the
        // mismatch between the desired and the effective runtime.
        if self.agent_turn_pending && state.status == SessionRuntimeSelectionStatus::Preparing {
            return div().into_any_element();
        }
        // The selected runtime is already visible in the composer selectors;
        // avoid reserving a persistent banner for the normal ready state.
        if !runtime_status_banner_is_visible(state.status) {
            return div().into_any_element();
        }
        let strings = self.strings();
        let display_label = |selection: &SessionRuntimeSelection| {
            self.runtime_catalog
                .as_ref()
                .and_then(|catalog| {
                    catalog
                        .options
                        .iter()
                        .find(|option| option.selection == *selection)
                })
                .map(|option| {
                    format!(
                        "{} / {} / {}",
                        option.agent_label,
                        runtime_auth_source_selection_label(
                            &selection.auth_source,
                            &option.auth_source_label,
                        ),
                        option.model_label
                    )
                })
                .unwrap_or_else(|| {
                    format!(
                        "{} / {} / {}",
                        selection.agent_id,
                        runtime_auth_source_placeholder_label(&selection.auth_source),
                        runtime_model_selection_label(&selection.model)
                    )
                })
        };
        let effective_label = display_label(&state.effective);
        let desired_label = display_label(&state.desired);
        let (icon, accent, title) = match state.status {
            SessionRuntimeSelectionStatus::Ready => (
                IconName::Check,
                cx.theme().success,
                format!("{} {effective_label}", strings.runtime_using),
            ),
            SessionRuntimeSelectionStatus::WaitingForCurrentWork => (
                IconName::Cpu,
                cx.theme().warning,
                format!("{} {desired_label}", strings.runtime_waiting),
            ),
            SessionRuntimeSelectionStatus::Preparing => (
                IconName::Cpu,
                cx.theme().warning,
                format!("{} {desired_label}", strings.runtime_preparing),
            ),
            SessionRuntimeSelectionStatus::FailedUsingPrevious => (
                IconName::TriangleAlert,
                cx.theme().danger,
                state
                    .actionable_error
                    .as_ref()
                    .map(|error| {
                        locale::localize_error_message(&format!(
                            "{}: {}",
                            error.code, error.message
                        ))
                    })
                    .unwrap_or_else(|| {
                        format!("{} {effective_label}", strings.runtime_still_using)
                    }),
            ),
        };
        // The Agent's refusal is the only explanation of *why* the switch did
        // not take. The product sentence says "configuration unavailable",
        // which names no cause and reads the same for an unknown model id, a
        // rejected option and a broken endpoint. Show the recorded reason, and
        // make the row grow instead of truncating it away: a reason cut at 30
        // characters explains nothing.
        let failure_detail = state
            .actionable_error
            .as_ref()
            .and_then(|error| error.detail.as_deref())
            // The Agent's refusal is evidence, not product copy: translate it
            // only when it is one of the runtime sentences this client owns,
            // and otherwise show it exactly as the Agent wrote it.
            .map(locale::localize_ui_message);
        let recovery_hint = state
            .actionable_error
            .as_ref()
            .and_then(|error| error.recovery_hint.as_deref())
            .map(locale::localize_ui_message);
        let show_retry = state.status == SessionRuntimeSelectionStatus::FailedUsingPrevious;
        let show_cancel = state.pending_switch_id.is_some();
        let can_reset = state.desired != state.effective;
        let content_max_width = session_content_max_width(self.ui_state.session.content_width);
        // The banner shares the content spine with the timeline it sits above.
        let content_insets = self.session_content_insets();

        h_flex()
            .w_full()
            .flex_none()
            .justify_center()
            .px(px(content_insets.horizontal))
            .pt_2()
            .child(
                h_flex()
                    .w_full()
                    .when_some(content_max_width, |this, max_width| {
                        this.max_w(px(max_width))
                    })
                    .min_h(px(36.0))
                    .when(failure_detail.is_some(), |this| this.items_start())
                    .gap_2()
                    .rounded_lg()
                    .border_1()
                    .border_color(if show_retry {
                        cx.theme().danger.opacity(0.55)
                    } else {
                        cx.theme().border
                    })
                    .bg(cx.theme().secondary.opacity(0.35))
                    .px_3()
                    .py_2()
                    .child(Icon::new(icon).small().text_color(accent))
                    .child(
                        v_flex()
                            .min_w_0()
                            .flex_1()
                            .child(
                                div()
                                    .whitespace_normal()
                                    .text_xs()
                                    .font_medium()
                                    .child(title),
                            )
                            .when_some(failure_detail, |this, detail| {
                                this.child(
                                    div()
                                        .whitespace_normal()
                                        .text_xs()
                                        .text_color(cx.theme().danger)
                                        .child(detail),
                                )
                            })
                            .when_some(recovery_hint, |this, hint| {
                                this.child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(hint),
                                )
                            }),
                    )
                    .when(show_cancel, |this| {
                        let cancel_session_id = session_id.cloned();
                        this.child(
                            Button::new("cancel-runtime-switch")
                                .xsmall()
                                .ghost()
                                .label(strings.sidebar_cancel)
                                .disabled(self.active_runtime_controls_pending())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.with_session_view_for_render(
                                        cancel_session_id.as_ref(),
                                        |this| this.cancel_runtime_switch(cx),
                                    )
                                })),
                        )
                    })
                    .when(show_retry, |this| {
                        let retry_session_id = session_id.cloned();
                        let reset_session_id = session_id.cloned();
                        this.child(
                            Button::new("retry-runtime-selection")
                                .xsmall()
                                .secondary()
                                .label(strings.retry)
                                .disabled(self.active_runtime_controls_pending())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.with_session_view_for_render(
                                        retry_session_id.as_ref(),
                                        |this| this.retry_runtime_selection(cx),
                                    )
                                })),
                        )
                        .child(
                            Button::new("reset-runtime-selection")
                                .xsmall()
                                .ghost()
                                .label(strings.runtime_use_current)
                                .disabled(self.active_runtime_controls_pending() || !can_reset)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.with_session_view_for_render(
                                        reset_session_id.as_ref(),
                                        |this| this.reset_runtime_selection(cx),
                                    )
                                })),
                        )
                    }),
            )
            .into_any_element()
    }

    /// The pane a session Composer's popovers belong to, as an element-id
    /// suffix.
    ///
    /// A popover keys its open state by element id, so a split needs one id per
    /// pane: shared, the panes are one popover repeated, and a chip pressed in
    /// one of them opens in all of them. The borrowed view names the pane.
    pub(in crate::app) fn composer_menu_scope(&self) -> String {
        match self.view_session_id.as_ref() {
            Some(session_id) => format!("@{}", session_id.as_str()),
            None => "@primary".to_string(),
        }
    }

    /// Whether the Composer being rendered belongs to the focused pane.
    ///
    /// The runtime menu flags live on the workbench while a group renders one
    /// Composer per pane, so a flag alone would paint the menu in every pane.
    /// Only the pane whose borrowed view is the selected session — the one that
    /// owns the keyboard — honours them.
    pub(in crate::app) fn composer_menu_scope_focused(&self) -> bool {
        let target = self
            .composer_runtime_menu_session_id
            .as_ref()
            .or(self.selected_session_id.as_ref());
        self.view_session_id.is_some() && self.view_session_id.as_ref() == target
    }
}
