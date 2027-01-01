use super::*;

impl VibexWorkbench {
    pub(in crate::app) fn render_composer_runtime_cascade(
        &mut self,
        desired: SessionRuntimeSelection,
        catalog: Arc<SessionRuntimeOptionCatalog>,
        projection: Rc<RuntimeCascadeProjection>,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected_option = catalog.options.iter().find(|option| {
            option.selection.agent_id == desired.agent_id
                && option.selection.auth_source == desired.auth_source
                && option.selection.model == desired.model
        });
        // The bar names the supplier and the model together, the way the home
        // page's chip does: two Providers can serve one model name, and a bar
        // that showed only the model left the reader unable to tell which one a
        // turn would run as. The pair is the same `supplier/model` the tooltip
        // and the panel's rows use, so one selection reads the same everywhere.
        // A long pair truncates inside the chip's own cap; the reasoning level
        // beside it keeps its width.
        let trigger_model_label = runtime_provider_model_label(selected_option, &desired);
        // The trigger names the run configuration, not just the model: the
        // reasoning level rides beside the model name so the reader can see
        // the whole choice without opening the panel. It is its own element,
        // not part of one label: a long model name truncates itself and must
        // not eat the depth on the way out.
        let effort_label = projection
            .reasoning_efforts
            .iter()
            .find(|choice| choice.value == runtime_reasoning_effort_value(Some(&desired)))
            .map(|choice| choice.label.clone());
        let mode_label = desired
            .mode_id
            .as_deref()
            .filter(|id| !id.is_empty())
            .and_then(|mode_id| {
                projection
                    .modes
                    .iter()
                    .find(|choice| choice.value == mode_id)
                    .map(|choice| choice.label.clone())
            });
        let chip_suffix = match (&mode_label, &effort_label) {
            (Some(mode), Some(effort)) => Some(format!("{mode} · {effort}")),
            (Some(mode), None) => Some(mode.clone()),
            (None, Some(effort)) => Some(effort.clone()),
            (None, None) => None,
        };
        let trigger_label = match &chip_suffix {
            Some(suffix) => format!("{trigger_model_label} · {suffix}"),
            None => trigger_model_label.clone(),
        };
        // The tooltip spells the pair out in words, and names the account on
        // its own line, so a truncated chip still leaves the whole selection
        // readable on hover.
        let account_label = runtime_selection_account_label(selected_option, &desired);
        let tooltip = format!(
            "{}: {trigger_label}\n{}: {account_label}",
            locale::text("Model", "模型", "模型"),
            locale::text("Authentication source", "认证方式", "認證方式"),
        );
        let model_icon = desired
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
        let content = runtime_selector_dropdown_content_parts(
            model_icon,
            trigger_model_label,
            chip_suffix,
            compact,
            cx,
        );
        let trigger_bounds_entity = cx.weak_entity();
        let trigger_session = self
            .view_session_id
            .as_ref()
            .map(|session_id| session_id.as_str().to_string());
        let tracked_content = div()
            .when(compact, |this| this.size_full())
            // A long provider/model name must not push the send action off a
            // narrow pane: the label truncates inside a bounded chip.
            .when(!compact, |this| {
                this.flex_none()
                    .max_w(px(COMPOSER_RUNTIME_CHIP_CONTENT_MAX_WIDTH))
                    .overflow_hidden()
            })
            .on_prepaint(move |bounds, _, cx| {
                let _ = trigger_bounds_entity.update(cx, |this, cx| {
                    let changed = this
                        .record_composer_geometry(trigger_session.as_deref(), |geometry| {
                            geometry.runtime_trigger_bounds = Some(bounds)
                        });
                    // A moved trigger only matters while a panel hangs off it.
                    if changed
                        && (this.composer_runtime_menu_open
                            || this.runtime_choice_menu_open.is_some())
                    {
                        cx.notify();
                    }
                });
            })
            .child(content);
        let cascade_session_id = self.view_session_id.clone();
        let trigger_press_session_id = cascade_session_id.clone();
        let trigger = Button::new("composer-runtime-model")
            .xsmall()
            .ghost()
            .h(px(32.0))
            .when(compact, |button| button.compact().w(px(32.0)))
            .when(!compact, |button| button.px_2())
            .tooltip(tooltip)
            .child(tracked_content)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, _| {
                    this.runtime_menu_trigger_press_was_open = this
                        .runtime_menu_closing_since
                        .is_some()
                        && (this.composer_runtime_menu_session_id.is_none()
                            || this.composer_runtime_menu_session_id == trigger_press_session_id);
                }),
            )
            .disabled(self.active_runtime_controls_pending());

        let menu_agent_id = self
            .composer_runtime_menu_agent_id
            .clone()
            .unwrap_or_else(|| desired.agent_id.clone());
        let menu_auth_source = self
            .composer_runtime_menu_auth_source
            .clone()
            .unwrap_or_else(|| desired.auth_source.clone());
        let preferred_model_selection = if desired.agent_id == menu_agent_id {
            Some(desired.clone())
        } else {
            self.ui_state
                .composer
                .runtime_selections_by_agent
                .get(&menu_agent_id)
                .cloned()
        };
        let model_choices = runtime_model_choices(
            &catalog,
            &menu_agent_id,
            &menu_auth_source,
            preferred_model_selection.as_ref(),
            &self.ui_state.composer.runtime_selections_by_model,
        );
        let menu_width = (self.last_visibility.layout.viewport_width as f32 - 32.0)
            .clamp(220.0, COMPOSER_RUNTIME_MENU_WIDTH);
        // The run options dock beside the model list as one column, so the
        // panel widens by the column instead of scattering the same choices
        // across the composer as separate chips.
        let options_docked = matches!(
            self.composer_runtime_menu_view,
            ComposerRuntimeMenuView::AuthSource
        ) && (!projection.reasoning_efforts.is_empty()
            || !projection.modes.is_empty()
            || !projection.features.is_empty());
        let panel_width = if options_docked {
            (menu_width + COMPOSER_RUNTIME_OPTIONS_COLUMN_WIDTH)
                .min(self.last_visibility.layout.viewport_width as f32 - 32.0)
        } else {
            menu_width
        };
        // See the new-session twin: one fixed height per viewport, so
        // switching Agent or typing a query never resizes the panel.
        let menu_max_height = (self.last_visibility.layout.viewport_height as f32 - 128.0)
            .clamp(160.0, COMPOSER_RUNTIME_MENU_MAX_HEIGHT);
        let menu_placement = composer_runtime_menu_placement(
            self.composer_geometry.runtime_trigger_bounds,
            self.last_visibility.layout.viewport_height as f32,
            menu_max_height,
            menu_max_height,
        );
        let separator = || {
            div()
                .mx(px(2.0))
                .my_1()
                .h(px(1.0))
                .flex_none()
                .bg(cx.theme().border.opacity(0.70))
        };
        // One pane owns the cascade. Every other pane's Composer shares the
        // flag, and a popover keys its open state by element id, so without both
        // the scope and the id below a chip pressed in one pane opened in all of
        // them — each one anchored to the last pane that painted a trigger.
        let focused_pane = self.composer_menu_scope_focused();
        let menu_open = self.composer_runtime_menu_open && focused_pane;
        let closing = self.runtime_menu_closing_since.filter(|_| focused_pane);
        let scope = self.composer_menu_scope();
        // The Composer is rebuilt on every timeline frame, and a closed popover
        // drops its content unpainted. Building the provider list anyway cost
        // more than the rest of the frame: it walks and copies the whole model
        // catalog.
        let menu_mounted = menu_open || closing.is_some();
        let menu_content = match self.composer_runtime_menu_view {
            _ if !menu_mounted => div().into_any_element(),
            ComposerRuntimeMenuView::AuthSource => self.render_provider_model_groups(
                &menu_agent_id,
                &catalog,
                Some(&desired),
                preferred_model_selection.as_ref(),
                self.composer_runtime_search.clone(),
                false,
                cx,
            ),
            ComposerRuntimeMenuView::Authentication => {
                self.render_runtime_authentication_menu(menu_agent_id, menu_auth_source, false, cx)
            }
            ComposerRuntimeMenuView::Model => {
                let agent_label = runtime_agent_label(&self.agent_snapshots, &menu_agent_id);
                let auth_source_label = runtime_auth_source_label(&catalog, &menu_auth_source);
                let agent_identity = format!("{} {agent_label}", menu_agent_id);
                let breadcrumb_agent_id = menu_agent_id.clone();
                let breadcrumb_back_agent_id = menu_agent_id.clone();
                let rows = model_choices
                    .into_iter()
                    .map(|choice| {
                        let selected = choice.selection.agent_id == desired.agent_id
                            && choice.selection.auth_source == desired.auth_source
                            && choice.selection.model == desired.model;
                        let selection = choice.selection;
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
                        Button::new(format!(
                            "composer-runtime-model:{}",
                            runtime_model_selection_key(&selection.model)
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
                                this.choose_runtime_selection(
                                    ComposerTarget::Session,
                                    selection.clone(),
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
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .h(px(34.0))
                            .flex_none()
                            .items_center()
                            .gap_1()
                            .px_1()
                            .child(
                                Button::new("composer-runtime-breadcrumb-agent")
                                    .xsmall()
                                    .ghost()
                                    .h(px(28.0))
                                    .max_w(px(132.0))
                                    .min_w_0()
                                    .px_1()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(
                                        h_flex()
                                            .min_w_0()
                                            .gap(px(5.0))
                                            .child(Icon::new(IconName::ArrowLeft).size(px(14.0)))
                                            .child(runtime_agent_icon(&agent_identity))
                                            .child(div().min_w_0().truncate().child(agent_label)),
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.navigate_composer_runtime_menu(
                                            ComposerRuntimeMenuView::AuthSource,
                                            Some(breadcrumb_back_agent_id.clone()),
                                            None,
                                            cx,
                                        )
                                    })),
                            )
                            .child(
                                Icon::new(IconName::ChevronRight)
                                    .size(px(14.0))
                                    .text_color(cx.theme().muted_foreground.opacity(0.70)),
                            )
                            .child(
                                Button::new("composer-runtime-breadcrumb-auth-source")
                                    .xsmall()
                                    .ghost()
                                    .h(px(28.0))
                                    .min_w_0()
                                    .flex_1()
                                    .px_1()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(
                                        h_flex()
                                            .min_w_0()
                                            .gap(px(5.0))
                                            .child(new_session_selector_icon(
                                                "icons/vibex/database.svg",
                                                theme::semantic_color(
                                                    "chart-2",
                                                    cx.theme().is_dark(),
                                                ),
                                            ))
                                            .child(
                                                div().min_w_0().truncate().child(auth_source_label),
                                            ),
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.navigate_composer_runtime_menu(
                                            ComposerRuntimeMenuView::AuthSource,
                                            Some(breadcrumb_agent_id.clone()),
                                            None,
                                            cx,
                                        )
                                    })),
                            ),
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
            .id("composer-runtime-cascade-content")
            .w(px(panel_width))
            .h(px(menu_placement.height))
            .min_h_0()
            .overflow_hidden()
            .rounded(px(COMPOSER_RUNTIME_CARD_RADIUS))
            .border_1()
            .border_color(theme::popover_border_color(cx.theme()))
            .bg(cx.theme().popover)
            .shadow_lg()
            .child(
                h_flex()
                    .size_full()
                    .min_h_0()
                    .child(
                        div()
                            .h_full()
                            .min_h_0()
                            .w(px(menu_width))
                            .min_w_0()
                            .flex_none()
                            .child(menu_content),
                    )
                    .when(options_docked && menu_mounted, |this| {
                        this.child(
                            div()
                                .h_full()
                                .w(px(1.0))
                                .flex_none()
                                .bg(cx.theme().border.opacity(0.70)),
                        )
                        .child(self.render_composer_runtime_options(&desired, &projection, cx))
                    }),
            );
        let open_session_id = cascade_session_id.clone();
        let popover = Popover::new(format!("composer-runtime-cascade{scope}"))
            .anchor(menu_placement.anchor)
            .appearance(false)
            // See the new-session twin: the exit timeline keeps the panel up.
            .open(menu_open || closing.is_some())
            .on_open_change(cx.listener(move |this, open, window, cx| {
                this.set_composer_runtime_menu_open_for(open_session_id.clone(), *open, window, cx)
            }))
            .trigger(trigger)
            .child(runtime_menu_motion(
                "composer-runtime-cascade".to_string(),
                closing,
                menu_panel,
            ))
            // 0.7.0 measures the trigger gap with `offset`; the anchor alone
            // picks the side. The legacy `top`/`bottom` inset would add to it.
            .offset(px(menu_placement.trigger_offset));
        div().flex_none().child(popover).into_any_element()
    }

    /// The run-options column docked beside the cascade's model list.
    ///
    /// One panel owns the whole run configuration: the model list picks what
    /// runs, this column tunes how it runs — reasoning levels first, then the
    /// conversation mode, then the feature toggles. Picking a level or a mode
    /// keeps the panel open so the reader can keep tuning; the model list's
    /// own pick still closes it, because that is the choice the panel was
    /// opened for.
    pub(in crate::app) fn render_composer_runtime_options(
        &mut self,
        desired: &SessionRuntimeSelection,
        projection: &RuntimeCascadeProjection,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rest_background = runtime_menu_rest_background(cx);
        let highlight_background = runtime_menu_highlight_background(cx);
        let selected_background = runtime_menu_selected_background(cx);
        let controls_pending = self.active_runtime_controls_pending();
        let scope = self.composer_menu_scope();
        let options_session_id = self.view_session_id.clone();
        // Each section wears the icon its chip carried on the composer, in
        // the same chart hue, so the run configuration reads the same here as
        // it did on the bar: thinking depth, conversation mode, then features.
        let is_dark = cx.theme().is_dark();
        let heading = |icon: AnyElement, label: String| {
            h_flex()
                .w_full()
                .flex_none()
                .items_center()
                .gap(px(6.0))
                .px(px(10.0))
                .pt(px(8.0))
                .pb(px(4.0))
                .text_size(type_scale::menu_section_title())
                .font_semibold()
                .text_color(cx.theme().muted_foreground)
                .child(icon)
                .child(label)
        };
        let effort_heading_icon = || {
            new_session_selector_icon(
                "icons/vibex/brain.svg",
                theme::semantic_color("chart-3", is_dark),
            )
        };
        let mode_heading_icon = || {
            new_session_selector_icon(
                "icons/vibex/shield-alert.svg",
                theme::semantic_color("chart-4", is_dark),
            )
        };
        let feature_icon = || {
            new_session_selector_icon(
                "icons/vibex/zap.svg",
                theme::semantic_color("chart-5", is_dark),
            )
        };
        let mut column = v_flex()
            .id(format!("composer-runtime-options{scope}"))
            .h_full()
            .min_h_0()
            .w(px(COMPOSER_RUNTIME_OPTIONS_COLUMN_WIDTH))
            .flex_none()
            .overflow_y_scroll()
            .scroll_gutter()
            .pb(px(6.0));
        if !projection.reasoning_efforts.is_empty() {
            let default_effort = runtime_default_reasoning_effort(&projection.reasoning_efforts);
            let selected_value = runtime_reasoning_effort_value(Some(desired));
            column = column.child(heading(
                effort_heading_icon(),
                locale::text("Thinking depth", "思考深度", "思考深度").to_string(),
            ));
            for choice in projection.reasoning_efforts.iter().cloned() {
                let selected = choice.value == selected_value
                    || (selected_value.is_empty()
                        && default_effort.as_deref() == Some(choice.value.as_str()));
                let is_default = default_effort.as_deref() == Some(choice.value.as_str());
                let row_id = format!("composer-runtime-options-effort:{}{scope}", choice.value);
                let selection = choice.selection;
                column = column.child(
                    div()
                        .id(SharedString::from(row_id.clone()))
                        .mx(px(6.0))
                        .h(px(COMPOSER_RUNTIME_CHOICE_ROW_HEIGHT))
                        .flex_none()
                        .px_2()
                        .flex()
                        .items_center()
                        .gap_2()
                        .rounded(px(6.0))
                        .cursor_pointer()
                        .text_size(type_scale::menu_row())
                        .bg(if selected {
                            selected_background
                        } else {
                            hover_blend(&row_id, rest_background, highlight_background)
                        })
                        .on_hover(hover_listener(cx.entity_id(), row_id.clone()))
                        .on_click(cx.listener({
                            let options_session_id = options_session_id.clone();
                            move |this, _, window, cx| {
                                this.composer_runtime_menu_session_id = options_session_id.clone();
                                this.choose_runtime_selection(
                                    ComposerTarget::Session,
                                    selection.clone(),
                                    window,
                                    cx,
                                );
                                // Tuning keeps the panel up: the reader came to
                                // configure the run, not to pick one level and
                                // start over.
                                this.runtime_menu_closing_since = None;
                                this.composer_runtime_menu_open = true;
                                this.composer_runtime_menu_session_id = options_session_id.clone();
                                cx.notify();
                            }
                        }))
                        .child(div().min_w_0().flex_1().truncate().child(choice.label))
                        .when(is_default, |this| {
                            this.child(runtime_menu_default_badge(cx))
                        })
                        .when(selected, |this| {
                            this.child(Icon::new(IconName::Check).size(px(14.0)))
                        }),
                );
            }
        }
        if !projection.modes.is_empty() {
            let selected_value = desired.mode_id.clone().unwrap_or_default();
            column = column.child(heading(
                mode_heading_icon(),
                locale::text("Conversation mode", "对话模式", "對話模式").to_string(),
            ));
            for choice in projection.modes.iter().cloned() {
                let selected = choice.value == selected_value;
                let row_id = format!("composer-runtime-options-mode:{}{scope}", choice.value);
                let selection = choice.selection;
                column = column.child(
                    div()
                        .id(SharedString::from(row_id.clone()))
                        .mx(px(6.0))
                        .h(px(COMPOSER_RUNTIME_CHOICE_ROW_HEIGHT))
                        .flex_none()
                        .px_2()
                        .flex()
                        .items_center()
                        .gap_2()
                        .rounded(px(6.0))
                        .cursor_pointer()
                        .text_size(type_scale::menu_row())
                        .bg(if selected {
                            selected_background
                        } else {
                            hover_blend(&row_id, rest_background, highlight_background)
                        })
                        .on_hover(hover_listener(cx.entity_id(), row_id.clone()))
                        .on_click(cx.listener({
                            let options_session_id = options_session_id.clone();
                            move |this, _, window, cx| {
                                this.composer_runtime_menu_session_id = options_session_id.clone();
                                this.choose_runtime_selection(
                                    ComposerTarget::Session,
                                    selection.clone(),
                                    window,
                                    cx,
                                );
                                this.runtime_menu_closing_since = None;
                                this.composer_runtime_menu_open = true;
                                this.composer_runtime_menu_session_id = options_session_id.clone();
                                cx.notify();
                            }
                        }))
                        .child(div().min_w_0().flex_1().truncate().child(choice.label))
                        .when(selected, |this| {
                            this.child(Icon::new(IconName::Check).size(px(14.0)))
                        }),
                );
            }
        }
        for feature in projection.features.iter().cloned() {
            let current = feature.value_for(&desired.config_values);
            let tooltip = runtime_feature_tooltip(&feature, current.as_ref());
            match feature.kind {
                SessionRuntimeFeatureKind::Toggle => {
                    let feature_id = feature.id.clone();
                    let checked = current.as_ref().is_some_and(|value| value.value == "true");
                    column =
                        column.child(
                            h_flex()
                                .mx(px(6.0))
                                .h(px(COMPOSER_RUNTIME_CHOICE_ROW_HEIGHT))
                                .flex_none()
                                .px_2()
                                .items_center()
                                .gap_2()
                                .child(feature_icon())
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex_1()
                                        .truncate()
                                        .text_size(type_scale::menu_row())
                                        .child(feature.label.clone()),
                                )
                                .child(
                                    Switch::new(SharedString::from(format!(
                                        "composer-runtime-options-feature-{}{scope}",
                                        feature.id
                                    )))
                                    .small()
                                    .checked(checked)
                                    .disabled(controls_pending)
                                    .tooltip(tooltip)
                                    .on_click(cx.listener(move |this, enabled: &bool, _, cx| {
                                        this.set_runtime_feature_value(
                                            RuntimeFeatureTarget::ActiveSession,
                                            &feature_id,
                                            enabled.to_string(),
                                            cx,
                                        )
                                    })),
                                ),
                        );
                }
                SessionRuntimeFeatureKind::Select => {
                    let values = runtime_feature_values(&feature);
                    let selected_value = current
                        .as_ref()
                        .map(|value| value.value.clone())
                        .unwrap_or_default();
                    column = column.child(heading(feature_icon(), feature.label.clone()));
                    for value in values {
                        let selected = value.value == selected_value;
                        let row_id = format!(
                            "composer-runtime-options-feature:{}:{}{scope}",
                            feature.id, value.value
                        );
                        let feature_id = feature.id.clone();
                        let next_value = value.value.clone();
                        let label = value.label.clone().unwrap_or_else(|| value.value.clone());
                        column = column.child(
                            div()
                                .id(SharedString::from(row_id.clone()))
                                .mx(px(6.0))
                                .h(px(COMPOSER_RUNTIME_CHOICE_ROW_HEIGHT))
                                .flex_none()
                                .px_2()
                                .flex()
                                .items_center()
                                .gap_2()
                                .rounded(px(6.0))
                                .cursor_pointer()
                                .text_size(type_scale::menu_row())
                                .bg(if selected {
                                    selected_background
                                } else {
                                    hover_blend(&row_id, rest_background, highlight_background)
                                })
                                .on_hover(hover_listener(cx.entity_id(), row_id.clone()))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.set_runtime_feature_value(
                                        RuntimeFeatureTarget::ActiveSession,
                                        &feature_id,
                                        next_value.clone(),
                                        cx,
                                    )
                                }))
                                .child(div().min_w_0().flex_1().truncate().child(label))
                                .when(selected, |this| {
                                    this.child(Icon::new(IconName::Check).size(px(14.0)))
                                }),
                        );
                    }
                }
                SessionRuntimeFeatureKind::String => {
                    // A free-text feature opens its own dialog, exactly as
                    // the chip it replaces did. The row names the feature and
                    // its current value; the dialog carries the description.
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
                    let row_id = format!("composer-runtime-options-string:{}{scope}", feature.id);
                    let feature_label = feature.label.clone();
                    column = column.child(
                        div()
                            .id(SharedString::from(row_id.clone()))
                            .mx(px(6.0))
                            .h(px(COMPOSER_RUNTIME_CHOICE_ROW_HEIGHT))
                            .flex_none()
                            .px_2()
                            .flex()
                            .items_center()
                            .gap_2()
                            .rounded(px(6.0))
                            .cursor_pointer()
                            .text_size(type_scale::menu_row())
                            .bg(hover_blend(&row_id, rest_background, highlight_background))
                            .on_hover(hover_listener(cx.entity_id(), row_id.clone()))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.prompt_runtime_feature_value(
                                    RuntimeFeatureTarget::ActiveSession,
                                    feature.clone(),
                                    window,
                                    cx,
                                )
                            }))
                            .child(feature_icon())
                            .child(div().min_w_0().flex_1().truncate().child(feature_label))
                            .child(
                                div()
                                    .flex_none()
                                    .max_w(px(88.0))
                                    .truncate()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(selected_label),
                            )
                            .child(
                                Icon::new(IconName::ChevronRight)
                                    .size(px(13.0))
                                    .text_color(cx.theme().muted_foreground),
                            ),
                    );
                }
            }
        }
        column.into_any_element()
    }

    /// What the terminal control does on this frame, in the reader's language.
    ///
    /// The control is the panel's toggle in panel mode, so the label has to
    /// name what the next press does, not just what the surface is.
    pub(in crate::app) fn composer_terminal_action_label(&self) -> &'static str {
        let panel_mode = self.composer_terminal_opens_in_panel();
        if self.composer_terminals.is_empty() {
            locale::text(
                "Create Composer terminal",
                "新建输入框终端",
                "新增輸入框終端",
            )
        } else if panel_mode && self.composer_terminal_panel_open {
            locale::text("Hide terminal panel", "隐藏终端面板", "隱藏終端面板")
        } else if panel_mode {
            locale::text("Show terminal panel", "显示终端面板", "顯示終端面板")
        } else {
            locale::text(
                "Switch to terminal mode",
                "切换到终端模式",
                "切換到終端模式",
            )
        }
    }

    pub(in crate::app) fn render_composer_terminal_menu(
        &mut self,
        size: f32,
        glyph: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // The mark lifts a step under the pointer: the footer's resting ink at
        // rest, the foreground's own ink while the wrapper reports hover. The
        // wrapper is what listens, because the tooltip below owns the button's
        // one hover listener.
        let terminal_hover_key = COMPOSER_TERMINAL_HOVER_KEY;
        let terminal_disabled = self.agent_action_pending || self.view_session_id.is_none();
        let ink = composer_instrument_ink(
            motion::hover_t(terminal_hover_key),
            COMPOSER_FOOTER_INSTRUMENT_REST_INK,
            cx,
        );
        let terminal_icon_t = if terminal_disabled {
            0.0
        } else {
            motion::icon_hover_t(terminal_hover_key)
        };
        composer_instrument_hover_target(
            COMPOSER_TERMINAL_HOVER_KEY,
            cx.entity_id(),
            Button::new("composer-terminal-menu")
                .ghost()
                .compact()
                .size(px(size))
                // The square is the glyph's seat, not a box around it: the kit pads
                // a sized button that carries children by a fifth of its side and
                // clips what escapes the padded box, which cut a hair off the
                // terminal frame's corners on a 22px seat. See the schedule button's
                // sized twin for the same rule.
                .p(px(0.0))
                .child(composer_instrument_glyph(
                    crate::animated_icon::AnimatedIcon::new(
                        crate::animated_icon::AnimatedIconKind::SquareTerminal,
                        terminal_icon_t,
                    ),
                    glyph,
                    ink,
                ))
                .tooltip(self.composer_terminal_action_label())
                .disabled(self.agent_action_pending || self.view_session_id.is_none())
                .on_click(cx.listener({
                    let terminal_session_id = self.view_session_id.clone();
                    move |this, _, window, cx| {
                        this.with_session_view_for_render(terminal_session_id.as_ref(), |this| {
                            this.toggle_composer_terminal(window.window_handle(), window, cx)
                        })
                    }
                })),
        )
    }

    pub(in crate::app) fn render_composer_terminal_tab(
        &mut self,
        pane_id: String,
        terminal: TerminalSession,
        terminal_ids: Vec<TerminalId>,
        selected_id: Option<&TerminalId>,
        can_split: bool,
        cx: &mut Context<Self>,
    ) -> Tab {
        let terminal_id = terminal.id.clone();
        let terminal_id_string = terminal_id.as_str().to_string();
        let title = terminal_tab_title(&terminal, &self.ui_state.terminal_tab_titles);
        let active = selected_id == Some(&terminal_id);
        let other_ids = terminal_ids
            .iter()
            .filter(|candidate| *candidate != &terminal_id)
            .cloned()
            .collect::<Vec<_>>();
        let mutation_pending = self.agent_action_pending;
        let drop_target = self.composer_terminal_drop_target.clone();
        let drag_entity = cx.weak_entity();
        let drag_target_pane_id = pane_id.clone();
        let drag_target_id = terminal_id_string.clone();
        let drag_drop_pane_id = pane_id.clone();
        let drag_drop_id = terminal_id_string.clone();
        let drag_payload = ComposerTerminalDrag {
            terminal_id: terminal_id_string.clone(),
            label: title.clone().into(),
        };
        let hover_group: SharedString =
            format!("composer-terminal-tab:{terminal_id_string}").into();
        let select_id = terminal_id.clone();
        let keyboard_select_id = terminal_id.clone();
        let close_id = terminal_id.clone();
        let middle_close_id = terminal_id.clone();
        let context_entity = cx.weak_entity();
        let context_close_id = terminal_id.clone();
        let context_other_ids = other_ids.clone();
        let context_all_ids = terminal_ids.clone();
        let context_rename_id = terminal_id.clone();
        let context_split_id = terminal_id_string.clone();
        let context_split_pane_id = pane_id.clone();
        let indicator_pane_id = pane_id.clone();

        // A folder `Tab` supplies the plate, the separator and the hover fill;
        // the tab keeps only what is specific to a Composer terminal: its drag
        // and drop, the middle-click close, focus, and its context menu.
        Tab::new()
            .selected(active)
            .min_w(px(120.0))
            .aria_label(title.clone())
            .aria_selected(active)
            .group(hover_group.clone())
            .text_xs()
            .cursor_pointer()
            .focusable()
            .tab_stop(true)
            .focus_visible(|style| {
                style.shadow(vec![
                    gpui::BoxShadow::new(px(0.0), px(0.0), cx.theme().ring).spread_radius(px(1.0)),
                ])
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.select_composer_terminal(select_id.clone(), window, cx)
            }))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "enter" || event.keystroke.key == "space" {
                    this.select_composer_terminal(keyboard_select_id.clone(), window, cx);
                    cx.stop_propagation();
                }
            }))
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |this, _, _, cx| {
                    this.kill_composer_terminal(middle_close_id.clone(), cx);
                    cx.stop_propagation();
                }),
            )
            .on_drag(drag_payload, move |drag, _, _, cx| {
                let _ = drag_entity.update(cx, |this, cx| {
                    this.composer_terminal_dragging = true;
                    this.composer_terminal_drop_target = None;
                    this.composer_terminal_pane_drop_target = None;
                    cx.notify();
                });
                cx.new(|_| drag.clone())
            })
            .on_drag_move(cx.listener(
                move |this, event: &DragMoveEvent<ComposerTerminalDrag>, _, cx| {
                    if !event.bounds.contains(&event.event.position) {
                        return;
                    }
                    let drag = event.drag(cx);
                    let next = (drag.terminal_id != drag_target_id).then_some(
                        ComposerTerminalDropTarget {
                            pane_id: drag_target_pane_id.clone(),
                            terminal_id: drag_target_id.clone(),
                            after: event.event.position.x >= event.bounds.center().x,
                        },
                    );
                    let next_pane = Some(ComposerTerminalPaneDropTarget {
                        pane_id: drag_target_pane_id.clone(),
                        region: ComposerTerminalPaneDropRegion::TabGroup,
                    });
                    if this.composer_terminal_drop_target != next
                        || this.composer_terminal_pane_drop_target != next_pane
                    {
                        this.composer_terminal_drop_target = next;
                        this.composer_terminal_pane_drop_target = next_pane;
                        cx.notify();
                    }
                },
            ))
            .on_drop(
                cx.listener(move |this, drag: &ComposerTerminalDrag, window, cx| {
                    cx.stop_propagation();
                    let target = this.composer_terminal_drop_target.take();
                    if let Some(target) = target
                        && target.pane_id == drag_drop_pane_id
                        && target.terminal_id == drag_drop_id
                    {
                        this.move_composer_terminal_relative_in_pane(
                            &drag.terminal_id,
                            &drag_drop_pane_id,
                            &target.terminal_id,
                            target.after,
                            window,
                            cx,
                        );
                    } else if drag.terminal_id != drag_drop_id {
                        this.move_composer_terminal_to_pane(
                            &drag.terminal_id,
                            &drag_drop_pane_id,
                            window,
                            cx,
                        );
                    } else {
                        this.clear_composer_terminal_drag_state();
                        cx.notify();
                    }
                }),
            )
            .child(
                // Everything the tab shows — and the right-click target — is
                // one child: `Tab` collects children as a list, and a menu
                // needs an element of its own to trigger from.
                h_flex()
                    .id(format!("composer-terminal-tab-body:{terminal_id_string}"))
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap_1p5()
                    .child(
                        Icon::new(IconName::SquareTerminal)
                            .size(px(14.0))
                            .flex_none(),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(title.clone()))
                    .child(
                        div()
                            .size(px(22.0))
                            .flex_none()
                            .opacity(if active { 0.72 } else { 0.0 })
                            .group_hover(&hover_group, |style| style.opacity(1.0))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
                            .child(
                                Button::new(format!(
                                    "close-composer-terminal:{terminal_id_string}"
                                ))
                                .xsmall()
                                .ghost()
                                .compact()
                                .size(px(22.0))
                                .icon(IconName::Close)
                                .tooltip(format!(
                                    "{}{}",
                                    locale::text("Close ", "关闭", "關閉"),
                                    title
                                ))
                                .disabled(mutation_pending)
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.kill_composer_terminal(close_id.clone(), cx);
                                        cx.stop_propagation();
                                    },
                                )),
                            ),
                    )
                    .context_menu(move |menu, _, _| {
                        let close_entity = context_entity.clone();
                        let close_id = context_close_id.clone();
                        let other_entity = context_entity.clone();
                        let other_ids = context_other_ids.clone();
                        let all_entity = context_entity.clone();
                        let all_ids = context_all_ids.clone();
                        let split_right_entity = context_entity.clone();
                        let split_right_id = context_split_id.clone();
                        let split_right_pane_id = context_split_pane_id.clone();
                        let split_down_entity = context_entity.clone();
                        let split_down_id = context_split_id.clone();
                        let split_down_pane_id = context_split_pane_id.clone();
                        let rename_entity = context_entity.clone();
                        let rename_id = context_rename_id.clone();
                        menu.item(
                            PopupMenuItem::new(locale::text(
                                "Close terminal",
                                "关闭终端",
                                "關閉終端機",
                            ))
                            .icon(IconName::Close)
                            .disabled(mutation_pending)
                            .on_click(move |_, _, cx| {
                                let _ = close_entity.update(cx, |this, cx| {
                                    this.kill_composer_terminal(close_id.clone(), cx)
                                });
                            }),
                        )
                        .item(
                            PopupMenuItem::new(locale::text(
                                "Close other terminals",
                                "关闭其他终端",
                                "關閉其他終端機",
                            ))
                            .disabled(mutation_pending || other_ids.is_empty())
                            .on_click(move |_, _, cx| {
                                let ids = other_ids.clone();
                                let _ = other_entity
                                    .update(cx, |this, cx| this.kill_composer_terminals(ids, cx));
                            }),
                        )
                        .item(
                            PopupMenuItem::new(locale::text(
                                "Close all terminals",
                                "关闭所有终端",
                                "關閉所有終端機",
                            ))
                            .disabled(mutation_pending || all_ids.is_empty())
                            .on_click(move |_, _, cx| {
                                let ids = all_ids.clone();
                                let _ = all_entity
                                    .update(cx, |this, cx| this.kill_composer_terminals(ids, cx));
                            }),
                        )
                        .separator()
                        .item(
                            PopupMenuItem::new(locale::text("Split right", "向右分屏", "向右分割"))
                                .icon(Icon::default().path("icons/vibex/chevrons-right.svg"))
                                .disabled(!can_split)
                                .on_click(move |_, window, cx| {
                                    let _ = split_right_entity.update(cx, |this, cx| {
                                        this.split_composer_terminal_pane(
                                            &split_right_id,
                                            &split_right_pane_id,
                                            PreviewSplitPosition::Right,
                                            window,
                                            cx,
                                        )
                                    });
                                }),
                        )
                        .item(
                            PopupMenuItem::new(locale::text("Split down", "向下分屏", "向下分割"))
                                .icon(Icon::default().path("icons/vibex/chevrons-down-up.svg"))
                                .disabled(!can_split)
                                .on_click(move |_, window, cx| {
                                    let _ = split_down_entity.update(cx, |this, cx| {
                                        this.split_composer_terminal_pane(
                                            &split_down_id,
                                            &split_down_pane_id,
                                            PreviewSplitPosition::Bottom,
                                            window,
                                            cx,
                                        )
                                    });
                                }),
                        )
                        .separator()
                        .item(
                            PopupMenuItem::new(locale::text(
                                "Rename terminal",
                                "重命名终端",
                                "重新命名終端機",
                            ))
                            .on_click(move |_, window, cx| {
                                let _ = rename_entity.update(cx, |this, cx| {
                                    this.prompt_rename_composer_terminal(
                                        rename_id.clone(),
                                        window,
                                        cx,
                                    )
                                });
                            }),
                        )
                    }),
            )
            .when_some(
                (cx.has_active_drag())
                    .then_some(drop_target)
                    .flatten()
                    .filter(|target| {
                        target.pane_id == indicator_pane_id
                            && target.terminal_id == terminal_id_string
                    })
                    .map(|target| target.after),
                |tab, after| {
                    tab.child(
                        div()
                            .absolute()
                            .top(px(4.0))
                            .bottom(px(4.0))
                            .w(px(2.0))
                            .rounded_full()
                            .bg(cx.theme().drag_border)
                            .map(|line| if after { line.right_0() } else { line.left_0() }),
                    )
                },
            )
    }

    /// The Composer terminal as the Composer itself: the input is replaced by
    /// the terminal card until the reader goes back to the conversation.
    pub(in crate::app) fn render_composer_terminal(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (min_terminal_height, max_terminal_height) = self.composer_terminal_height_limits();
        let terminal_height = self
            .composer_terminal_height
            .clamp(min_terminal_height, max_terminal_height);
        let content_max_width = session_content_max_width(self.ui_state.session.content_width);
        let content_insets = self.session_content_insets();
        let resize_handle = if self.composer_terminal_expanded {
            None
        } else {
            Some(self.render_composer_terminal_resize_handle(cx))
        };
        let card = self.render_composer_terminal_card(ComposerTerminalChrome::Composer, window, cx);

        v_flex()
            .id("agent-composer-terminal")
            .relative()
            .when(!self.composer_terminal_expanded, |this| this.flex_none())
            .when(self.composer_terminal_expanded, |this| {
                this.flex_1().min_h_0().pt_4()
            })
            .items_center()
            .bg(cx.theme().background)
            .px(px(content_insets.horizontal))
            .py_2()
            .when_some(resize_handle, |this, handle| this.child(handle))
            .child(
                v_flex()
                    .w_full()
                    .when_some(content_max_width, |this, max_width| {
                        this.max_w(px(max_width))
                    })
                    .when(!self.composer_terminal_expanded, |this| {
                        this.h(px(terminal_height))
                    })
                    .when(self.composer_terminal_expanded, |this| {
                        this.flex_1().min_h_0()
                    })
                    .min_w_0()
                    .overflow_hidden()
                    .child(card),
            )
            .into_any_element()
    }

    /// The Composer terminal as a full-width panel under the workbench.
    ///
    /// The panel is the bottom row of the shell — the sidebar keeps its own
    /// column, everything else rises by the panel's height — so it runs the
    /// whole width the Composer works in and the rail is not left standing
    /// beside it. It is not mounted at all while there is no terminal to show:
    /// an empty panel would lift the Composer for an empty state the Composer's
    /// own terminal button already answers.
    pub(in crate::app) fn render_composer_terminal_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.composer_terminal_panel_mounted || self.composer_terminals.is_empty() {
            return None;
        }
        let (min_terminal_height, max_terminal_height) = self.composer_terminal_height_limits();
        // Maximizing a docked panel means taking the tallest height the window
        // can spare, not the whole column: the Composer above it stays on
        // screen, so the reader keeps the input the terminal was opened from.
        let expanded = self.composer_terminal_expanded;
        let terminal_height = if expanded {
            max_terminal_height
        } else {
            self.composer_terminal_height
                .clamp(min_terminal_height, max_terminal_height)
        };
        let floating_sheets = self.is_floating_sheets_style();
        let top_gutter = if floating_sheets {
            0.0
        } else {
            COMPOSER_TERMINAL_RESIZE_HANDLE_HEIGHT_PX
        };
        // The panel sits on the window's bottom edge in Tiled mode, so its
        // height includes the resize strip above it; in FloatingSheets mode the
        // tab strip sits flush against the top of the rounded Sheet card and
        // the resize handle lives in the external inter-sheet gap.
        let panel_height = terminal_height + top_gutter;
        let resize_handle = if expanded || floating_sheets {
            None
        } else {
            Some(self.render_composer_terminal_resize_handle(cx))
        };
        let card = self.render_composer_terminal_card(ComposerTerminalChrome::Panel, window, cx);
        let panel = v_flex()
            .id("agent-composer-terminal-panel")
            .relative()
            .w_full()
            .min_w_0()
            .flex_none()
            .overflow_hidden()
            .when(!floating_sheets, |this| {
                this.bg(cx.theme().background)
                    .pt(px(COMPOSER_TERMINAL_RESIZE_HANDLE_HEIGHT_PX))
            })
            .when_some(resize_handle, |this, handle| this.child(handle))
            .child(
                v_flex()
                    .w_full()
                    .h(px(terminal_height))
                    // The open/close transition animates the panel's own
                    // height. This box keeps the height the terminal was
                    // sized for, so the grid is not laid out through a
                    // shrinking box: an intermediate height used to be
                    // committed as the PTY size, leaving a reopened terminal
                    // one row tall. The panel's overflow clips the box while
                    // it travels.
                    .flex_none()
                    .min_w_0()
                    .overflow_hidden()
                    .child(card),
            );
        if self.ui_state.appearance.reduced_motion {
            return Some(panel.into_any_element());
        }
        // A closed panel stays mounted for one transition so the workbench
        // settles back down instead of snapping.
        Some(if self.composer_terminal_panel_open {
            Transition::new(COMPOSER_TERMINAL_PANEL_TRANSITION_DURATION)
                .ease(motion::EASE.easing())
                .height(px(0.0), px(panel_height))
                .fade(0.0, 1.0)
                .apply(panel, "composer-terminal-panel-open")
                .into_any_element()
        } else {
            Transition::new(COMPOSER_TERMINAL_PANEL_TRANSITION_DURATION)
                .ease(motion::EASE.easing())
                .height(px(panel_height), px(0.0))
                .fade(1.0, 0.0)
                .apply(panel, "composer-terminal-panel-close")
                .into_any_element()
        })
    }

    /// The terminal card both hosts share: tab strip, shell picker and the live
    /// surface. `chrome` decides only how the card is shelled and which two
    /// trailing toolbar buttons it carries.
    pub(in crate::app) fn render_composer_terminal_card(
        &mut self,
        chrome: ComposerTerminalChrome,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !cx.has_active_drag()
            && (self.composer_terminal_dragging
                || self.composer_terminal_drop_target.is_some()
                || self.composer_terminal_pane_drop_target.is_some())
        {
            self.clear_composer_terminal_drag_state();
        }
        let terminals = order_terminal_sessions(
            self.composer_terminals.clone(),
            &self.ui_state.terminal.tab_order,
        );
        let ordered_ids = terminals
            .iter()
            .map(|terminal| terminal.id.as_str().to_string())
            .collect::<Vec<_>>();
        let preferred_active = self
            .selected_composer_terminal_id
            .as_ref()
            .map(|id| id.as_str().to_string());
        self.composer_terminal_split
            .sync_terminals(&ordered_ids, preferred_active.as_deref());
        self.ensure_visible_composer_terminal_surfaces(window, cx);
        let terminal_ids = terminals
            .iter()
            .map(|terminal| terminal.id.clone())
            .collect::<Vec<_>>();
        let terminal_map: BTreeMap<String, TerminalSession> = terminals
            .iter()
            .cloned()
            .map(|terminal| (terminal.id.as_str().to_string(), terminal))
            .collect();
        let selected_id = self
            .composer_terminal_split
            .focused_active_terminal_id()
            .and_then(|active_id| {
                terminals
                    .iter()
                    .find(|terminal| terminal.id.as_str() == active_id)
                    .map(|terminal| terminal.id.clone())
            })
            .or_else(|| self.selected_composer_terminal_id.clone());
        let selected_terminal = selected_id.as_ref().and_then(|selected| {
            terminals
                .iter()
                .find(|terminal| &terminal.id == selected)
                .cloned()
        });
        let selected_shell = selected_terminal
            .as_ref()
            .map(|terminal| terminal.shell.clone())
            .unwrap_or_default();
        let selected_shell_label = if selected_shell.is_empty() {
            "Shell".to_string()
        } else {
            terminal_shell_label(&selected_shell)
        };
        let shell_options = composer_terminal_shell_options(
            (!selected_shell.is_empty()).then_some(selected_shell.as_str()),
        );
        let shell_entity = cx.weak_entity();
        let shell_terminal_id = selected_id.clone();
        let selected_shell_path = selected_shell.clone();
        let card_color = theme::semantic_color("card", cx.theme().is_dark());
        let shell_menu = Button::new("composer-terminal-shell")
            .xsmall()
            .ghost()
            .max_w(px(260.0))
            .tooltip(if selected_shell.is_empty() {
                locale::text(
                    "Select a terminal shell",
                    "选择终端 Shell",
                    "選擇終端機 Shell",
                )
                .to_string()
            } else {
                selected_shell.clone()
            })
            .disabled(
                self.agent_action_pending || selected_id.is_none() || shell_options.is_empty(),
            )
            .child(
                h_flex()
                    .min_w_0()
                    .gap_2()
                    .child(Icon::new(IconName::SquareTerminal).small())
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .child(selected_shell_label),
                    )
                    .child(Icon::new(IconName::ChevronDown).size(px(13.0))),
            )
            .dropdown_menu(move |menu, _, _| {
                let mut menu = menu;
                for (label, path) in &shell_options {
                    let entity = shell_entity.clone();
                    let terminal_id = shell_terminal_id.clone();
                    let shell = path.clone();
                    menu = menu.item(
                        PopupMenuItem::new(format!("{label}  {path}"))
                            .checked(path == &selected_shell_path)
                            .on_click(move |_, _, cx| {
                                if let Some(terminal_id) = terminal_id.clone() {
                                    let _ = entity.update(cx, |this, cx| {
                                        this.switch_composer_terminal_shell(
                                            terminal_id,
                                            shell.clone(),
                                            cx,
                                        )
                                    });
                                }
                            }),
                    );
                }
                menu
            });
        let toolbar = h_flex()
            .h(px(34.0))
            .flex_none()
            .min_w_0()
            .items_center()
            .gap_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .px_2()
            .child(shell_menu)
            .child(div().flex_1())
            .when(chrome == ComposerTerminalChrome::Composer, |this| {
                this.child(
                    Button::new("back-to-conversation")
                        .xsmall()
                        .ghost()
                        .icon(IconName::ArrowLeft)
                        .label(locale::text(
                            "Back to conversation",
                            "返回对话框",
                            "返回對話框",
                        ))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.composer_terminal_mode = false;
                            this.sync_composer_terminal_surface_activity(cx);
                            cx.notify();
                        })),
                )
            })
            .when(chrome == ComposerTerminalChrome::Panel, |this| {
                this.child(
                    Button::new("collapse-composer-terminal-panel")
                        .xsmall()
                        .ghost()
                        .icon(IconName::ArrowDown)
                        .label(locale::text(
                            "Collapse panel",
                            "收起终端面板",
                            "收合終端機面板",
                        ))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.set_composer_terminal_panel_open(false, cx);
                        })),
                )
            })
            .child(
                Button::new("toggle-composer-terminal-expanded")
                    .xsmall()
                    .ghost()
                    .compact()
                    .icon(if self.composer_terminal_expanded {
                        IconName::Minimize
                    } else {
                        IconName::Maximize
                    })
                    .tooltip(if self.composer_terminal_expanded {
                        match chrome {
                            ComposerTerminalChrome::Composer => {
                                locale::text("Collapse terminal", "收起终端", "收合終端機")
                            }
                            ComposerTerminalChrome::Panel => {
                                locale::text("Restore panel", "还原面板", "還原面板")
                            }
                        }
                    } else {
                        match chrome {
                            ComposerTerminalChrome::Composer => {
                                locale::text("Expand terminal", "展开终端", "展開終端機")
                            }
                            ComposerTerminalChrome::Panel => {
                                locale::text("Maximize panel", "最大化面板", "最大化面板")
                            }
                        }
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.composer_terminal_expanded = !this.composer_terminal_expanded;
                        cx.notify();
                    })),
            );
        let card_border = cx.theme().border;
        let is_split = self.composer_terminal_split.is_split();
        // The card takes the height its host grants it. Both hosts size the
        // card's container — a fixed terminal height, or the expanded page —
        // and the live surface only lays its grid out against a definite box,
        // so a card left at its content height would draw the chrome and no
        // terminal at all.
        let mut card = v_flex()
            .w_full()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .when(chrome == ComposerTerminalChrome::Composer, |this| {
                this.rounded(px(8.0)).border_1().border_color(card_border)
            })
            // The panel is docked to the window's bottom edge in Tiled mode: a
            // top hairline separates it from the Composer without drawing a
            // card the width of the page. FloatingSheets mode already frames
            // the outer rounded card with a 1 px specular border.
            .when(
                chrome == ComposerTerminalChrome::Panel && !self.is_floating_sheets_style(),
                |this| this.border_t_1().border_color(card_border),
            )
            .bg(card_color);

        if is_split {
            let root = self.composer_terminal_split.root.clone();
            let split_body =
                self.render_composer_terminal_split_node(root, &terminal_map, &terminal_ids, cx);
            card = card.child(toolbar).child(
                div()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .overflow_hidden()
                    .child(split_body),
            );
        } else {
            let main_pane_id = self.composer_terminal_split.first_pane_id();
            let can_split = self
                .composer_terminal_split
                .can_split_from_pane(&main_pane_id, &main_pane_id);
            let tabs = terminals
                .iter()
                .cloned()
                .map(|terminal| {
                    self.render_composer_terminal_tab(
                        main_pane_id.clone(),
                        terminal,
                        terminal_ids.clone(),
                        selected_id.as_ref(),
                        can_split,
                        cx,
                    )
                })
                .collect::<Vec<_>>();
            let selected_surface = selected_id.as_ref().and_then(|selected| {
                self.composer_terminal_surfaces
                    .get(selected.as_str())
                    .cloned()
            });
            let drop_shield = self.render_composer_terminal_drop_shield(&main_pane_id, cx);
            card = card
                .child(
                    h_flex()
                        // The folder tabs are 32px tall over a 4px top padding, so
                        // the header is exactly the strip they were drawn for.
                        .h(px(36.0))
                        .flex_none()
                        .min_w_0()
                        .bg(theme::tab_strip_plate(cx.theme()))
                        .border_b_1()
                        .border_color(cx.theme().border)
                        .child(
                            // The folder bar scrolls itself, wheel included, and
                            // keeps a clicked tab in view; the card only supplies
                            // the strip's height and the button beside it.
                            // Content width, shrinking only when the tabs outgrow
                            // the card, so "new terminal" follows the last tab while
                            // they fit and returns to the card's edge once they
                            // scroll.
                            TabBar::new("composer-terminal-tabs")
                                .folder()
                                .h_full()
                                .min_w_0()
                                .max_width(px(220.0))
                                .bg(cx.theme().transparent)
                                .when_some(
                                    terminals.iter().position(|terminal| {
                                        selected_id.as_ref() == Some(&terminal.id)
                                    }),
                                    |bar, index| bar.selected_index(index),
                                )
                                .children(tabs),
                        )
                        .child(
                            // Matches the editor strip's "new tab" button: the same
                            // ghost, compact presentation and leading gap, and no
                            // divider or fixed width — the button is a tab-strip
                            // action, not a separate cell of the header.
                            Button::new("new-composer-terminal")
                                .small()
                                .ghost()
                                .compact()
                                .ml_1()
                                .flex_none()
                                .icon(IconName::Plus)
                                .text_color(cx.theme().muted_foreground)
                                .tooltip(locale::text("New terminal", "新建终端", "新增終端機"))
                                .disabled(
                                    self.agent_action_pending || self.view_session_id.is_none(),
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.create_composer_terminal(window.window_handle(), cx)
                                })),
                        ),
                )
                .child(toolbar)
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .min_w_0()
                        .overflow_hidden()
                        .when_some(selected_surface, |surface, terminal| {
                            surface.child(terminal.cached(StyleRefinement::default().size_full()))
                        })
                        .when(selected_terminal.is_none(), |surface| {
                            surface.child(
                                EmptyState::new()
                                    .size_full()
                                    .gap_2()
                                    .header(EmptyHeader::new().description(
                                        EmptyDescription::new().child(locale::text(
                                            "No Composer terminal",
                                            "暂无编辑器终端",
                                            "暫無編輯器終端機",
                                        )),
                                    ))
                                    .content(
                                        EmptyContent::new().child(
                                            Button::new("create-first-composer-terminal")
                                                .small()
                                                .primary()
                                                .icon(IconName::Plus)
                                                .label(locale::text(
                                                    "New terminal",
                                                    "新建终端",
                                                    "新增終端機",
                                                ))
                                                .disabled(
                                                    self.agent_action_pending
                                                        || self.view_session_id.is_none(),
                                                )
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.create_composer_terminal(
                                                        window.window_handle(),
                                                        cx,
                                                    )
                                                })),
                                        ),
                                    ),
                            )
                        })
                        .when_some(drop_shield, |surface, shield| surface.child(shield)),
                );
        }
        card.into_any_element()
    }

    fn render_composer_terminal_split_node(
        &mut self,
        node: ComposerTerminalSplitNode,
        terminal_map: &BTreeMap<String, TerminalSession>,
        all_terminal_ids: &[TerminalId],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match node {
            ComposerTerminalSplitNode::Pane { pane } => {
                self.render_composer_terminal_pane(pane, terminal_map, all_terminal_ids, cx)
            }
            ComposerTerminalSplitNode::Split {
                id,
                direction,
                children,
                sizes,
            } => {
                let weak = cx.weak_entity();
                let resize_id = id.clone();
                let mut group = match direction {
                    SplitDirection::Horizontal => h_resizable(id),
                    SplitDirection::Vertical => v_resizable(id),
                }
                .on_resize(move |state, _, cx| {
                    let values = state
                        .read(cx)
                        .sizes()
                        .iter()
                        .map(|size| size.as_f32())
                        .collect::<Vec<_>>();
                    let total = values.iter().sum::<f32>();
                    if total > 0.0 {
                        let normalized = values.into_iter().map(|value| value / total).collect();
                        let _ = weak.update(cx, |this, cx| {
                            this.resize_composer_terminal_split(&resize_id, normalized, cx);
                        });
                    }
                });
                for (index, child) in children.into_iter().enumerate() {
                    let ratio = sizes.get(index).copied().unwrap_or(0.5).clamp(0.05, 0.95);
                    group = group.child(
                        resizable_panel()
                            .size(px(600.0 * ratio))
                            .size_range(px(120.0)..gpui::Pixels::MAX)
                            .child(self.render_composer_terminal_split_node(
                                child,
                                terminal_map,
                                all_terminal_ids,
                                cx,
                            )),
                    );
                }
                group.into_any_element()
            }
        }
    }

    fn render_composer_terminal_pane(
        &mut self,
        pane: ComposerTerminalPane,
        terminal_map: &BTreeMap<String, TerminalSession>,
        all_terminal_ids: &[TerminalId],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane_id = pane.id.clone();
        let pane_terminals = pane
            .terminal_ids
            .iter()
            .filter_map(|id| terminal_map.get(id).cloned())
            .collect::<Vec<_>>();
        let active_terminal = pane
            .active_terminal_id
            .as_deref()
            .and_then(|id| terminal_map.get(id))
            .or_else(|| pane_terminals.first())
            .cloned();
        let active_id = active_terminal.as_ref().map(|terminal| terminal.id.clone());
        let active_surface = active_id.as_ref().and_then(|selected| {
            self.composer_terminal_surfaces
                .get(selected.as_str())
                .cloned()
        });
        let can_split = self
            .composer_terminal_split
            .can_split_from_pane(&pane_id, &pane_id);
        let tabs = pane_terminals
            .iter()
            .cloned()
            .map(|terminal| {
                self.render_composer_terminal_tab(
                    pane_id.clone(),
                    terminal,
                    all_terminal_ids.to_vec(),
                    active_id.as_ref(),
                    can_split,
                    cx,
                )
            })
            .collect::<Vec<_>>();
        let tab_group_drop_active = cx.has_active_drag()
            && self
                .composer_terminal_pane_drop_target
                .as_ref()
                .is_some_and(|target| {
                    target.pane_id == pane_id
                        && target.region == ComposerTerminalPaneDropRegion::TabGroup
                });
        let strip_bg = if tab_group_drop_active {
            cx.theme().primary.opacity(0.10)
        } else {
            theme::tab_strip_plate(cx.theme())
        };
        let card_color = theme::semantic_color("card", cx.theme().is_dark());
        let focus_pane_id = pane_id.clone();
        let strip_drag_pane_id = pane_id.clone();
        let strip_drop_pane_id = pane_id.clone();
        let new_tab_pane_id = pane_id.clone();
        let drop_shield = self.render_composer_terminal_drop_shield(&pane_id, cx);

        v_flex()
            .id(format!("composer-terminal-pane:{pane_id}"))
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .bg(card_color)
            .capture_any_mouse_down(cx.listener(move |this, _, _, cx| {
                if this.composer_terminal_split.focused_pane_id != focus_pane_id {
                    this.focus_composer_terminal_pane(&focus_pane_id, cx);
                }
            }))
            .child(
                h_flex()
                    .id(format!("composer-terminal-tab-strip:{pane_id}"))
                    .relative()
                    .h(px(36.0))
                    .flex_none()
                    .min_w_0()
                    .bg(strip_bg)
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .on_drag_move(cx.listener(
                        move |this, event: &DragMoveEvent<ComposerTerminalDrag>, _, cx| {
                            if !event.bounds.contains(&event.event.position) {
                                return;
                            }
                            let next = Some(ComposerTerminalPaneDropTarget {
                                pane_id: strip_drag_pane_id.clone(),
                                region: ComposerTerminalPaneDropRegion::TabGroup,
                            });
                            if this.composer_terminal_pane_drop_target != next
                                || this.composer_terminal_drop_target.is_some()
                            {
                                this.composer_terminal_pane_drop_target = next;
                                this.composer_terminal_drop_target = None;
                                cx.notify();
                            }
                        },
                    ))
                    .on_drop(
                        cx.listener(move |this, drag: &ComposerTerminalDrag, window, cx| {
                            cx.stop_propagation();
                            this.move_composer_terminal_to_pane(
                                &drag.terminal_id,
                                &strip_drop_pane_id,
                                window,
                                cx,
                            );
                        }),
                    )
                    .child(
                        TabBar::new(format!("composer-terminal-tabs:{pane_id}"))
                            .folder()
                            .h_full()
                            .min_w_0()
                            .max_width(px(220.0))
                            .bg(cx.theme().transparent)
                            .when_some(
                                pane_terminals
                                    .iter()
                                    .position(|terminal| active_id.as_ref() == Some(&terminal.id)),
                                |bar, index| bar.selected_index(index),
                            )
                            .children(tabs),
                    )
                    .child(
                        Button::new(format!("new-composer-terminal:{pane_id}"))
                            .small()
                            .ghost()
                            .compact()
                            .ml_1()
                            .flex_none()
                            .icon(IconName::Plus)
                            .text_color(cx.theme().muted_foreground)
                            .tooltip(locale::text("New terminal", "新建终端", "新增終端機"))
                            .disabled(self.agent_action_pending || self.view_session_id.is_none())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.create_composer_terminal_in_pane(
                                    Some(new_tab_pane_id.clone()),
                                    window.window_handle(),
                                    cx,
                                );
                            })),
                    )
                    .child(div().flex_1())
                    .when(tab_group_drop_active, |this| {
                        this.child(tab_strip_drop_cue(cx.theme().primary.opacity(0.60)))
                    }),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .overflow_hidden()
                    .when_some(active_surface, |surface, terminal| {
                        surface.child(terminal.cached(StyleRefinement::default().size_full()))
                    })
                    .when_some(drop_shield, |surface, shield| surface.child(shield)),
            )
            .into_any_element()
    }

    fn render_composer_terminal_drop_shield(
        &self,
        pane_id: &str,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let drop_region = cx
            .has_active_drag()
            .then_some(self.composer_terminal_pane_drop_target.as_ref())
            .flatten()
            .filter(|target| {
                target.pane_id == pane_id
                    && target.region != ComposerTerminalPaneDropRegion::TabGroup
            })
            .map(|target| target.region);
        let show_shield = cx.has_active_drag() && self.composer_terminal_dragging;
        if !show_shield && drop_region.is_none() {
            return None;
        }
        let drag_pane_id = pane_id.to_string();
        let drop_pane_id = pane_id.to_string();
        let border_color = cx.theme().primary.opacity(0.45);
        let fill_color = cx.theme().primary.opacity(0.15);
        Some(
            div()
                .id(format!("composer-terminal-drop-shield:{pane_id}"))
                .absolute()
                .inset_0()
                .on_drag_move(cx.listener(
                    move |this, event: &DragMoveEvent<ComposerTerminalDrag>, _, cx| {
                        if !event.bounds.contains(&event.event.position) {
                            return;
                        }
                        let drag = event.drag(cx);
                        let source_pane_id = this
                            .composer_terminal_split
                            .pane_containing_terminal(&drag.terminal_id);
                        let same_pane = source_pane_id.as_deref() == Some(drag_pane_id.as_str());
                        let same_pane_tab_count = this
                            .composer_terminal_split
                            .find_pane(&drag_pane_id)
                            .map(|pane| pane.terminal_ids.len())
                            .unwrap_or(0);
                        let can_split_more = source_pane_id.as_deref().is_some_and(|src| {
                            this.composer_terminal_split
                                .can_split_from_pane(src, &drag_pane_id)
                        });
                        let next = composer_terminal_pane_drop_region(
                            event.bounds,
                            event.event.position,
                            same_pane,
                            same_pane_tab_count,
                            can_split_more,
                        )
                        .map(|region| ComposerTerminalPaneDropTarget {
                            pane_id: drag_pane_id.clone(),
                            region,
                        });
                        if this.composer_terminal_pane_drop_target != next
                            || this.composer_terminal_drop_target.is_some()
                        {
                            this.composer_terminal_pane_drop_target = next;
                            this.composer_terminal_drop_target = None;
                            cx.notify();
                        }
                    },
                ))
                .on_drop(
                    cx.listener(move |this, drag: &ComposerTerminalDrag, window, cx| {
                        cx.stop_propagation();
                        let region = this
                            .composer_terminal_pane_drop_target
                            .take()
                            .filter(|target| target.pane_id == drop_pane_id)
                            .map(|target| target.region);
                        match region {
                            Some(ComposerTerminalPaneDropRegion::Left) => {
                                this.split_composer_terminal_pane(
                                    &drag.terminal_id,
                                    &drop_pane_id,
                                    PreviewSplitPosition::Left,
                                    window,
                                    cx,
                                );
                            }
                            Some(ComposerTerminalPaneDropRegion::Right) => {
                                this.split_composer_terminal_pane(
                                    &drag.terminal_id,
                                    &drop_pane_id,
                                    PreviewSplitPosition::Right,
                                    window,
                                    cx,
                                );
                            }
                            Some(ComposerTerminalPaneDropRegion::Top) => {
                                this.split_composer_terminal_pane(
                                    &drag.terminal_id,
                                    &drop_pane_id,
                                    PreviewSplitPosition::Top,
                                    window,
                                    cx,
                                );
                            }
                            Some(ComposerTerminalPaneDropRegion::Bottom) => {
                                this.split_composer_terminal_pane(
                                    &drag.terminal_id,
                                    &drop_pane_id,
                                    PreviewSplitPosition::Bottom,
                                    window,
                                    cx,
                                );
                            }
                            Some(
                                ComposerTerminalPaneDropRegion::Content
                                | ComposerTerminalPaneDropRegion::TabGroup,
                            ) => {
                                this.move_composer_terminal_to_pane(
                                    &drag.terminal_id,
                                    &drop_pane_id,
                                    window,
                                    cx,
                                );
                            }
                            None => {
                                this.clear_composer_terminal_drag_state();
                                cx.notify();
                            }
                        }
                    }),
                )
                .when(
                    drop_region == Some(ComposerTerminalPaneDropRegion::Left),
                    |overlay| {
                        overlay.child(
                            div()
                                .absolute()
                                .top_2()
                                .left_2()
                                .bottom_2()
                                .right(relative(0.5))
                                .rounded(px(6.0))
                                .border_1()
                                .border_color(border_color)
                                .bg(fill_color),
                        )
                    },
                )
                .when(
                    drop_region == Some(ComposerTerminalPaneDropRegion::Right),
                    |overlay| {
                        overlay.child(
                            div()
                                .absolute()
                                .top_2()
                                .right_2()
                                .bottom_2()
                                .left(relative(0.5))
                                .rounded(px(6.0))
                                .border_1()
                                .border_color(border_color)
                                .bg(fill_color),
                        )
                    },
                )
                .when(
                    drop_region == Some(ComposerTerminalPaneDropRegion::Top),
                    |overlay| {
                        overlay.child(
                            div()
                                .absolute()
                                .top_2()
                                .left_2()
                                .right_2()
                                .bottom(relative(0.5))
                                .rounded(px(6.0))
                                .border_1()
                                .border_color(border_color)
                                .bg(fill_color),
                        )
                    },
                )
                .when(
                    drop_region == Some(ComposerTerminalPaneDropRegion::Bottom),
                    |overlay| {
                        overlay.child(
                            div()
                                .absolute()
                                .top(relative(0.5))
                                .left_2()
                                .right_2()
                                .bottom_2()
                                .rounded(px(6.0))
                                .border_1()
                                .border_color(border_color)
                                .bg(fill_color),
                        )
                    },
                )
                .when(
                    drop_region == Some(ComposerTerminalPaneDropRegion::Content),
                    |overlay| {
                        overlay.child(
                            div()
                                .absolute()
                                .inset_2()
                                .rounded(px(6.0))
                                .border_1()
                                .border_color(border_color)
                                .bg(fill_color),
                        )
                    },
                )
                .into_any_element(),
        )
    }

    pub(in crate::app) fn render_composer_terminal_resize_handle(
        &mut self,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let resize_active = self.composer_terminal_resize_drag.is_some();
        let (min_height, max_height) = self.composer_terminal_height_limits();
        let drag_target = cx.weak_entity();
        let seam_key = resize_seam::seam_hover_key("composer-terminal");
        div()
            .id("composer-terminal-resize-handle")
            .role(Role::Splitter)
            .aria_label(locale::text(
                "Resize terminal height",
                "调整终端高度",
                "調整終端機高度",
            ))
            .aria_orientation(Orientation::Vertical)
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(px(COMPOSER_TERMINAL_RESIZE_HANDLE_HEIGHT_PX))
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
                    this.composer_terminal_resize_drag = Some(ComposerTerminalResizeDragState {
                        start_window_y,
                        start_height: this.composer_terminal_height.clamp(min_height, max_height),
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
                // The seam line rides the terminal card's top hairline (the
                // card begins one pixel below the strip's bottom edge).
                resize_seam::seam_line(&seam_key, cx.theme().border, false, resize_active, true)
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom(px(1.0))
                    .h(px(1.0)),
            )
            .into_any_element()
    }

    pub(in crate::app) fn render_inline_composer_attachments(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if !matches!(
            self.runtime_status,
            RuntimeStatus::Starting | RuntimeStatus::Ready
        ) {
            return Vec::new();
        }
        let mut rendered = Vec::new();
        let primary = if self.composer_queue_editing_id.is_some() {
            Some((
                self.composer_queue_edit_input.clone(),
                self.composer_queue_edit_attachments.clone(),
                self.composer_queue_edit_geometry.input_bounds,
                "queue-edit".to_string(),
            ))
        } else if let Some(edit) = self.inline_user_message_edit.as_ref() {
            Some((
                self.user_message_edit_input.clone(),
                edit.attachments.clone(),
                edit.geometry.input_bounds,
                "user-message-edit".to_string(),
            ))
        } else if self.new_session_open {
            Some((
                self.new_session_input.clone(),
                self.new_session_attachments.clone(),
                self.new_session_composer_geometry.input_bounds,
                "new-session".to_string(),
            ))
        } else if self.ui_state.workbench.active_tab == "agent"
            && !self.composer_terminal_mode
            && self.selected_session_id.is_some()
        {
            Some((
                self.composer_input_entity()
                    .unwrap_or_else(|| self.new_session_input.clone()),
                self.composer_attachments.clone(),
                self.composer_geometry.input_bounds,
                "primary".to_string(),
            ))
        } else {
            None
        };
        if let Some((input, attachments, Some(input_bounds), scope)) = primary {
            rendered.extend(self.render_inline_composer_attachments_for(
                input,
                attachments,
                input_bounds,
                &scope,
                cx,
            ));
        }
        if self.ui_state.workbench.active_tab == "agent"
            && !self.new_session_open
            && self.preview_panel_open()
        {
            let side_chat_targets: Vec<_> = self
                .pinned_side_chat_session_ids()
                .into_iter()
                .filter_map(|sid| {
                    let view = self.session_views.get(&sid)?;
                    if view.composer_terminal_mode || view.composer_attachments.is_empty() {
                        return None;
                    }
                    let input = view.composer_input.clone()?;
                    let bounds = view.composer_geometry.input_bounds?;
                    Some((
                        input,
                        view.composer_attachments.clone(),
                        bounds,
                        format!("side-chat-{sid}"),
                    ))
                })
                .collect();
            for (input, attachments, input_bounds, scope) in side_chat_targets {
                rendered.extend(self.render_inline_composer_attachments_for(
                    input,
                    attachments,
                    input_bounds,
                    &scope,
                    cx,
                ));
            }
        }
        rendered
    }

    pub(in crate::app) fn render_inline_composer_attachments_for(
        &self,
        input: Entity<TextareaState>,
        attachments: Vec<InlineComposerAttachment>,
        input_bounds: gpui::Bounds<Pixels>,
        scope: &str,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if attachments.is_empty() {
            return Vec::new();
        }

        let text = input.read(cx).value().to_string();
        let visible_rows = input.read(cx).visible_row_range();
        // `range_to_bounds` reports a box measured inside the textarea's own
        // frame, so the viewport it is clipped against has to be that frame. The
        // tracked `input_bounds` belongs to the slot wrapping the textarea: a
        // different box with its own padding, which scrolls and grows with the
        // surface. Comparing the two offsets made a marker that is plainly on
        // screen fail the test, drop its chip and leave the raw `attachment_…_vbx`
        // marker showing. The slot stays as the fallback for the frame before the
        // textarea has laid itself out.
        let textarea_bounds = input.read(cx).input_bounds();
        let viewport_bounds = if textarea_bounds.is_empty() {
            input_bounds
        } else {
            textarea_bounds
        };
        let (preview_width, preview_height) = composer_image_hover_preview_max_size(
            self.last_visibility.layout.viewport_width as f32,
            self.last_visibility.layout.viewport_height as f32,
        );
        attachments
            .into_iter()
            .enumerate()
            .filter_map(|(index, inline_attachment)| {
                let range = inline_attachment.range_in(&text)?;
                let row = composer_buffer_row_for_offset(&text, range.start);
                if !visible_rows
                    .as_ref()
                    .is_some_and(|rows| rows.contains(&row))
                {
                    return None;
                }
                let bounds = input.read(cx).range_to_bounds(&range)?;
                if !composer_attachment_bounds_are_visible(bounds, viewport_bounds) {
                    return None;
                }
                let attachment = inline_attachment.attachment;
                let attachment_id = attachment.id.clone();
                let label = attachment.label.clone();
                let is_image = attachment.is_image();
                let is_pasted_text = attachment.is_pasted_text();
                let chip_kind = if is_image {
                    vibex_ui::inline_token::InlineTokenKind::Image
                } else if is_pasted_text {
                    vibex_ui::inline_token::InlineTokenKind::Paste
                } else {
                    vibex_ui::inline_token::InlineTokenKind::File
                };
                let chip_color = inline_tokens::inline_token_color(chip_kind, cx);
                let chip_bg = inline_tokens::inline_token_opaque_chip_bg(chip_color, 0.14, cx);
                let chip_hover_bg =
                    inline_tokens::inline_token_opaque_chip_bg(chip_color, 0.22, cx);
                let chip_border = inline_tokens::inline_token_opaque_chip_bg(chip_color, 0.34, cx);
                let chip_hover_border =
                    inline_tokens::inline_token_opaque_chip_bg(chip_color, 0.55, cx);
                let preview_attachment = attachment.clone();
                let paste_attachment = attachment.clone();
                let tab_attachment = attachment.clone();
                let tab_path = (!is_image && !is_pasted_text)
                    .then(|| self.composer_attachment_tab_path(&attachment))
                    .flatten();
                let preview_source = attachment.path.as_ref().filter(|_| is_image).map(|path| {
                    Arc::<std::path::Path>::from(std::path::PathBuf::from(path).into_boxed_path())
                });
                let paste_preview_path = attachment
                    .path
                    .as_ref()
                    .filter(|_| is_pasted_text)
                    .map(std::path::PathBuf::from);
                let paste_target = is_pasted_text.then(|| {
                    if scope == "new-session" {
                        crate::pasted_text_preview::ComposerPasteTarget::NewSession {
                            attachment_id: attachment_id.clone(),
                        }
                    } else if scope == "user-message-edit" {
                        crate::pasted_text_preview::ComposerPasteTarget::UserMessageEdit {
                            attachment_id: attachment_id.clone(),
                        }
                    } else if scope == "queue-edit" {
                        crate::pasted_text_preview::ComposerPasteTarget::QueueEdit {
                            attachment_id: attachment_id.clone(),
                        }
                    } else if let Some(sid) = scope
                        .strip_prefix("side-chat-")
                        .and_then(|id| VibexSessionId::parse(id).ok())
                    {
                        crate::pasted_text_preview::ComposerPasteTarget::MainComposer {
                            session_id: Some(sid),
                            attachment_id: attachment_id.clone(),
                        }
                    } else {
                        crate::pasted_text_preview::ComposerPasteTarget::MainComposer {
                            session_id: None,
                            attachment_id: attachment_id.clone(),
                        }
                    }
                });
                let paste_tooltip_entity = cx.weak_entity();
                let paste_tooltip_locale = self.resolved_locale();
                let paste_tooltip_label = label.clone();
                let token_width = f32::from(bounds.size.width).max(24.0);
                let action_label = format!(
                    "{}: {label}",
                    if is_image {
                        locale::text("Preview image", "预览图片", "預覽圖片")
                    } else if is_pasted_text {
                        locale::text("Preview pasted text", "预览粘贴内容", "預覽貼上內容")
                    } else {
                        locale::text("Open attachment", "打开附件", "開啟附件")
                    }
                );

                Some(
                    h_flex()
                        .id(format!(
                            "inline-composer-attachment-{scope}-{index}-{attachment_id}"
                        ))
                        .absolute()
                        .left(bounds.origin.x - px(1.0))
                        .top(bounds.origin.y)
                        .w(px(token_width + 2.0))
                        .h(bounds.size.height)
                        .min_w_0()
                        .items_center()
                        .gap(px(5.5))
                        .overflow_hidden()
                        .rounded(px(6.0))
                        .border_1()
                        .border_color(chip_border)
                        .bg(chip_bg)
                        .px(px(7.0))
                        .text_sm()
                        .font_weight(FontWeight(500.0))
                        .text_color(chip_color)
                        .role(Role::Button)
                        .aria_label(action_label)
                        .hover(move |style| {
                            style
                                .bg(chip_hover_bg)
                                .border_color(chip_hover_border)
                                .text_color(chip_color)
                        })
                        .child(inline_tokens::inline_token_icon(
                            chip_kind,
                            None,
                            None,
                            (chip_kind == vibex_ui::inline_token::InlineTokenKind::File)
                                .then(|| {
                                    inline_tokens::resolve_file_icon_kind(
                                        attachment.path.as_deref(),
                                        Some(&label),
                                    )
                                })
                                .flatten(),
                            px(13.0),
                            chip_color,
                            cx,
                        ))
                        .child(div().min_w_0().flex_1().truncate().child(label.clone()))
                        .when_some(preview_source, |this, image_source| {
                            let tooltip_source = image_source.clone();
                            this.cursor_pointer()
                                .tooltip(move |window, cx| {
                                    let image_source = tooltip_source.clone();
                                    Tooltip::element(move |_, _| {
                                        div()
                                            .max_w(px(preview_width
                                                - COMPOSER_IMAGE_HOVER_PREVIEW_PADDING * 2.0))
                                            .max_h(px(preview_height
                                                - COMPOSER_IMAGE_HOVER_PREVIEW_PADDING * 2.0))
                                            .overflow_hidden()
                                            .rounded(px(9.0))
                                            .child(
                                                img(image_source.clone())
                                                    .max_w_full()
                                                    .max_h(px(preview_height
                                                        - COMPOSER_IMAGE_HOVER_PREVIEW_PADDING
                                                            * 2.0))
                                                    .object_fit(ObjectFit::Contain),
                                            )
                                    })
                                    .m_0()
                                    .rounded(px(12.0))
                                    .p(px(6.0))
                                    .shadow_lg()
                                    .build(window, cx)
                                })
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_attachment_preview(
                                        preview_attachment.clone(),
                                        true,
                                        window,
                                        cx,
                                    )
                                }))
                        })
                        .when_some(paste_preview_path, |this, paste_path| {
                            this.cursor_pointer()
                                .tooltip(move |window, cx| {
                                    let snippet = paste_tooltip_entity
                                        .update(cx, |this, _| {
                                            this.pasted_text_preview_cache
                                                .get_or_load_path(&paste_path)
                                        })
                                        .ok()
                                        .flatten();
                                    let tooltip_label = paste_tooltip_label.clone();
                                    Tooltip::element(move |_, cx| {
                                        crate::pasted_text_preview::render_pasted_text_tooltip_body(
                                            &tooltip_label,
                                            snippet.as_ref(),
                                            paste_tooltip_locale,
                                            cx,
                                        )
                                    })
                                    .m_0()
                                    .rounded(px(12.0))
                                    .p_0()
                                    .shadow_lg()
                                    .build(window, cx)
                                })
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_composer_pasted_text_preview(
                                        paste_attachment.clone(),
                                        paste_target.clone(),
                                        window,
                                        cx,
                                    )
                                }))
                        })
                        .when_some(tab_path, |this, _| {
                            this.cursor_pointer().on_click(cx.listener(
                                move |this, _, window, cx| {
                                    this.open_composer_attachment_in_tab(
                                        &tab_attachment,
                                        window,
                                        cx,
                                    )
                                },
                            ))
                        })
                        .into_any_element(),
                )
            })
            .collect()
    }

    pub(in crate::app) fn render_attachment_image_preview(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.release_preview_textures(window);
        self.sync_attachment_editor_texture();
        let preview = self.attachment_image_preview.clone()?;
        let viewport_width = self.last_visibility.layout.viewport_width as f32;
        let viewport_height = self.last_visibility.layout.viewport_height as f32;
        let layout = attachment_image_preview_layout(
            preview.intrinsic_size,
            preview.zoom,
            viewport_width,
            viewport_height,
        );
        let image_width = layout.image_width;
        let image_height = layout.image_height;
        let (pan_x, pan_y) = layout.clamp_pan(preview.pan_x, preview.pan_y);
        let can_pan = layout.can_pan();
        let dragging = preview.drag.is_some();
        let zoom_label = format!("{}%", (preview.zoom * 100.0).round() as u32);
        let save_source = preview.attachment.path.clone().unwrap_or_default();
        let save_label = preview.attachment.label.clone();
        let copy_source = save_source.clone();
        let copy_mime_type = preview.attachment.mime_type.clone();
        let copy_entity = cx.weak_entity();
        let image_source = preview.image_source;
        // While editing, draw the working pixels directly. They are uploaded as
        // one `RenderImage`, so a pointer sample paints this frame instead of
        // waiting for an asynchronous PNG decode — which is what used to blink
        // the picture out from under the cursor. Outside the editor, the source
        // file stays the element's image.
        let working_image = preview
            .rendered
            .as_ref()
            .map(|rendered| rendered.render.clone());
        let image_element = match working_image {
            Some(image) => img(image)
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            None => img(image_source)
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
        };
        let editable = preview.editable;
        let editing = preview.editing;
        let selected_tool = preview.tool;
        let can_undo = preview
            .edit_session
            .as_ref()
            .is_some_and(|session| session.can_undo());
        let can_redo = preview
            .edit_session
            .as_ref()
            .is_some_and(|session| session.can_redo());
        let text_input = self.image_editor_text_input.clone();

        let attachment_preview = div()
            .id("attachment-image-preview")
            .absolute()
            .inset_0()
            .occlude()
            .overflow_hidden()
            .bg(gpui::black().opacity(0.80))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this
                        .attachment_image_preview
                        .as_ref()
                        .is_some_and(|preview| preview.editing)
                    {
                        cx.stop_propagation();
                    } else {
                        this.close_attachment_preview(cx);
                    }
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                if event.dragging()
                    && this
                        .attachment_image_preview
                        .as_ref()
                        .is_some_and(|preview| preview.editing && preview.edit_drag.is_some())
                {
                    this.update_attachment_edit_gesture(
                        f32::from(event.position.x),
                        f32::from(event.position.y),
                        cx,
                    );
                    window.prevent_default();
                    cx.stop_propagation();
                } else if event.dragging()
                    && this
                        .attachment_image_preview
                        .as_ref()
                        .is_some_and(|preview| preview.drag.is_some())
                {
                    this.update_attachment_preview_drag(
                        f32::from(event.position.x),
                        f32::from(event.position.y),
                        cx,
                    );
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this
                        .attachment_image_preview
                        .as_ref()
                        .is_some_and(|preview| preview.edit_drag.is_some())
                    {
                        this.finish_attachment_edit_gesture(cx);
                    } else {
                        this.finish_attachment_preview_drag(cx);
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this
                        .attachment_image_preview
                        .as_ref()
                        .is_some_and(|preview| preview.edit_drag.is_some())
                    {
                        this.finish_attachment_edit_gesture(cx);
                    } else {
                        this.finish_attachment_preview_drag(cx);
                    }
                }),
            )
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                let y = match event.delta {
                    ScrollDelta::Lines(point) | ScrollDelta::Pages(point) => point.y,
                    ScrollDelta::Pixels(point) => f32::from(point.y),
                };
                if y != 0.0 {
                    this.adjust_attachment_preview_zoom(if y > 0.0 { 0.12 } else { -0.12 }, cx);
                }
                cx.stop_propagation();
            }))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .overflow_hidden()
                    .px(px(IMAGE_PREVIEW_HORIZONTAL_PADDING))
                    .pt(px(IMAGE_PREVIEW_VERTICAL_PADDING))
                    .pb(px(IMAGE_PREVIEW_VERTICAL_PADDING))
                    .child(
                        div()
                            .flex_none()
                            .w(px(image_width))
                            .h(px(image_height))
                            .relative()
                            .left(px(pan_x))
                            .top(px(pan_y))
                            .when(editing, |this| this.cursor_crosshair())
                            .when(can_pan && !editing && !dragging, |this| this.cursor_grab())
                            .when(can_pan && !editing && dragging, |this| {
                                this.cursor_grabbing()
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                    if this
                                        .attachment_image_preview
                                        .as_ref()
                                        .is_some_and(|preview| preview.editing)
                                    {
                                        this.begin_attachment_edit_gesture(
                                            f32::from(event.position.x),
                                            f32::from(event.position.y),
                                            cx,
                                        );
                                    } else if can_pan {
                                        this.begin_attachment_preview_drag(
                                            f32::from(event.position.x),
                                            f32::from(event.position.y),
                                            cx,
                                        );
                                    }
                                    window.prevent_default();
                                    cx.stop_propagation();
                                }),
                            )
                            .context_menu(move |menu, _, _| {
                                let copy_entity = copy_entity.clone();
                                let source = copy_source.clone();
                                let mime_type = copy_mime_type.clone();
                                menu.item(
                                    PopupMenuItem::new(locale::text(
                                        "Copy image",
                                        "复制图片",
                                        "複製圖片",
                                    ))
                                    .icon(IconName::Copy)
                                    .on_click(
                                        move |_, _, cx| {
                                            let _ = copy_entity.update(cx, |this, cx| {
                                                this.copy_attachment_preview_image(
                                                    &source,
                                                    mime_type.as_deref(),
                                                    cx,
                                                );
                                            });
                                        },
                                    ),
                                )
                            })
                            .child(image_element),
                    ),
            )
            .child(
                h_flex()
                    .absolute()
                    .top(px(16.0))
                    .right(px(16.0))
                    .items_center()
                    .gap_2()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .when(editable && !editing, |this| {
                        this.child(
                            Button::new("edit-attachment-preview")
                                .ghost()
                                .compact()
                                .size(px(40.0))
                                .rounded(gpui_component::button::ButtonRounded::Size(px(999.0)))
                                .bg(cx.theme().foreground.opacity(0.12))
                                .text_color(cx.theme().foreground)
                                .icon(Icon::default().path("icons/vibex/pencil.svg"))
                                .tooltip(locale::text("Edit image", "编辑图片", "編輯圖片"))
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.toggle_attachment_editor(cx)),
                                ),
                        )
                    })
                    .when(editing, |this| {
                        this.child(
                            h_flex()
                                .items_center()
                                .gap(px(2.0))
                                .rounded(px(10.0))
                                .bg(cx.theme().foreground.opacity(0.12))
                                .p(px(3.0))
                                .children(ImageEditTool::ALL.into_iter().map(|tool| {
                                    let selected = selected_tool == tool;
                                    Button::new(format!("attachment-edit-tool-{}", tool.id()))
                                        .ghost()
                                        .compact()
                                        .size(px(32.0))
                                        .when(selected, |button| button.primary())
                                        .icon(match tool {
                                            ImageEditTool::Crop => {
                                                Icon::default().path("icons/vibex/scissors.svg")
                                            }
                                            ImageEditTool::Brush => {
                                                Icon::default().path("icons/vibex/pencil.svg")
                                            }
                                            ImageEditTool::Text => {
                                                Icon::new(IconName::CaseSensitive)
                                            }
                                            ImageEditTool::Rectangle => Icon::default()
                                                .path("icons/vibex/rectangle-outline.svg"),
                                            ImageEditTool::Circle => Icon::default()
                                                .path("icons/vibex/circle-outline.svg"),
                                            ImageEditTool::Arrow => Icon::new(IconName::ArrowUp),
                                            ImageEditTool::Mosaic => {
                                                Icon::default().path("icons/vibex/mosaic.svg")
                                            }
                                        })
                                        .tooltip(match tool {
                                            ImageEditTool::Crop => {
                                                locale::text("Crop", "裁剪", "裁剪")
                                            }
                                            ImageEditTool::Brush => {
                                                locale::text("Brush", "笔画", "筆畫")
                                            }
                                            ImageEditTool::Text => {
                                                locale::text("Text", "文字", "文字")
                                            }
                                            ImageEditTool::Rectangle => {
                                                locale::text("Rectangle", "矩形框", "矩形框")
                                            }
                                            ImageEditTool::Circle => {
                                                locale::text("Circle", "圆形框", "圓形框")
                                            }
                                            ImageEditTool::Arrow => {
                                                locale::text("Arrow", "箭头", "箭頭")
                                            }
                                            ImageEditTool::Mosaic => {
                                                locale::text("Mosaic", "马赛克", "馬賽克")
                                            }
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.select_attachment_edit_tool(tool, cx)
                                        }))
                                }))
                                .when(selected_tool == ImageEditTool::Text, |this| {
                                    this.child(
                                        div()
                                            .w(px(120.0))
                                            .h(px(30.0))
                                            .rounded(px(6.0))
                                            .bg(cx.theme().background)
                                            .child(
                                                Textarea::new(&text_input)
                                                    .appearance(false)
                                                    .size_full(),
                                            ),
                                    )
                                })
                                .child(
                                    Button::new("undo-attachment-edit")
                                        .ghost()
                                        .compact()
                                        .size(px(32.0))
                                        .icon(IconName::Undo2)
                                        .disabled(!can_undo)
                                        .tooltip(locale::text("Undo edit", "撤销编辑", "復原編輯"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.undo_attachment_edit(cx)
                                        })),
                                )
                                .child(
                                    Button::new("redo-attachment-edit")
                                        .ghost()
                                        .compact()
                                        .size(px(32.0))
                                        .icon(IconName::Redo2)
                                        .disabled(!can_redo)
                                        .tooltip(locale::text("Redo edit", "重做编辑", "重做編輯"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.redo_attachment_edit(cx)
                                        })),
                                )
                                .child(
                                    Button::new("cancel-attachment-edit")
                                        .ghost()
                                        .compact()
                                        .size(px(32.0))
                                        .icon(IconName::Close)
                                        .tooltip(locale::text(
                                            "Cancel editing",
                                            "取消编辑",
                                            "取消編輯",
                                        ))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.cancel_attachment_editor(cx)
                                        })),
                                )
                                .child(
                                    Button::new("finish-attachment-edit")
                                        .primary()
                                        .compact()
                                        .size(px(32.0))
                                        .icon(IconName::Check)
                                        .tooltip(locale::text(
                                            "Finish editing",
                                            "完成编辑",
                                            "完成編輯",
                                        ))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.toggle_attachment_editor(cx)
                                        })),
                                ),
                        )
                    })
                    .child(
                        Button::new("save-attachment-preview")
                            .ghost()
                            .compact()
                            .size(px(40.0))
                            .rounded(gpui_component::button::ButtonRounded::Size(px(999.0)))
                            .bg(cx.theme().foreground.opacity(0.12))
                            .text_color(cx.theme().foreground)
                            .icon(
                                Icon::default()
                                    .path("icons/vibex/download.svg")
                                    .size(px(18.0)),
                            )
                            .tooltip(locale::text("Save image", "保存图片", "儲存圖片"))
                            .disabled(self.composer_attachment_task.is_some())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.choose_attachment_save_copy(
                                    save_source.clone(),
                                    save_label.clone(),
                                    cx,
                                )
                            })),
                    )
                    .child(
                        Button::new("close-attachment-preview")
                            .ghost()
                            .compact()
                            .size(px(40.0))
                            .rounded(gpui_component::button::ButtonRounded::Size(px(999.0)))
                            .bg(cx.theme().foreground.opacity(0.12))
                            .text_color(cx.theme().foreground)
                            .icon(IconName::Close)
                            .tooltip(locale::text(
                                "Close image preview",
                                "关闭图片预览",
                                "關閉圖片預覽",
                            ))
                            .on_click(
                                cx.listener(|this, _, _, cx| this.close_attachment_preview(cx)),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom(px(24.0))
                    .justify_center()
                    .px_6()
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(5.0))
                            .rounded(px(999.0))
                            .border_1()
                            .border_color(cx.theme().border.opacity(0.80))
                            .bg(cx.theme().popover.opacity(0.72))
                            .p(px(5.0))
                            .shadow_lg()
                            .text_color(cx.theme().popover_foreground)
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(
                                Button::new("attachment-preview-zoom-out")
                                    .ghost()
                                    .compact()
                                    .size(px(32.0))
                                    .rounded(gpui_component::button::ButtonRounded::Size(px(999.0)))
                                    .icon(IconName::Minus)
                                    .tooltip(locale::text("Zoom out", "缩小", "縮小"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.adjust_attachment_preview_zoom(-0.25, cx)
                                    })),
                            )
                            .child(
                                Button::new("attachment-preview-reset-zoom")
                                    .ghost()
                                    .compact()
                                    .h(px(32.0))
                                    .min_w(px(68.0))
                                    .px(px(7.0))
                                    .label(zoom_label)
                                    .tooltip(locale::text("Reset zoom", "重置缩放", "重設縮放"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.set_attachment_preview_zoom(1.0, cx)
                                    })),
                            )
                            .child(
                                Button::new("attachment-preview-zoom-in")
                                    .ghost()
                                    .compact()
                                    .size(px(32.0))
                                    .rounded(gpui_component::button::ButtonRounded::Size(px(999.0)))
                                    .icon(IconName::Plus)
                                    .tooltip(locale::text("Zoom in", "放大", "放大"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.adjust_attachment_preview_zoom(0.25, cx)
                                    })),
                            ),
                    ),
            );
        // Entrance fade + lift: the overlay mounts once when opened, so the
        // one-shot animation replays only on a fresh open.
        Some(
            motion::overlay_in("attachment-image-preview-enter", attachment_preview)
                .into_any_element(),
        )
    }

    pub(in crate::app) fn render_conversation_find(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.conversation_find_open {
            return None;
        }
        let match_count = self.conversation_find_matches(cx).len();
        let current = if match_count == 0 {
            "0/0".to_string()
        } else {
            format!(
                "{}/{}",
                self.conversation_find_active_index + 1,
                match_count
            )
        };
        let previous_label = locale::text("Previous match", "上一项", "上一項");
        let next_label = locale::text("Next match", "下一项", "下一項");
        let close_label = locale::text("Close find", "关闭查找", "關閉尋找");
        Some(
            h_flex()
                .id("conversation-find-bar")
                .w_full()
                .flex_none()
                .justify_center()
                .border_b_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().background)
                .px_4()
                .py_2()
                .child(
                    h_flex()
                        .w_full()
                        .max_w(px(720.0))
                        .items_center()
                        .gap_2()
                        .child(
                            Input::new(&self.conversation_find)
                                .h(px(34.0))
                                .min_w_0()
                                .flex_1()
                                .prefix(
                                    Icon::new(IconName::Search)
                                        .small()
                                        .text_color(cx.theme().muted_foreground),
                                ),
                        )
                        .child(
                            div()
                                .w(px(54.0))
                                .flex_none()
                                .text_center()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(current),
                        )
                        .child(
                            Button::new("conversation-find-previous")
                                .small()
                                .ghost()
                                .compact()
                                .size(px(32.0))
                                .icon(IconName::ArrowUp)
                                .tooltip(previous_label)
                                .disabled(match_count == 0)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.select_next_conversation_find_match(-1, cx)
                                })),
                        )
                        .child(
                            Button::new("conversation-find-next")
                                .small()
                                .ghost()
                                .compact()
                                .size(px(32.0))
                                .icon(IconName::ArrowDown)
                                .tooltip(next_label)
                                .disabled(match_count == 0)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.select_next_conversation_find_match(1, cx)
                                })),
                        )
                        .child(
                            Button::new("conversation-find-close")
                                .small()
                                .ghost()
                                .compact()
                                .size(px(32.0))
                                .icon(IconName::Close)
                                .tooltip(close_label)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.close_conversation_find(window, cx)
                                })),
                        ),
                )
                .into_any_element(),
        )
    }

    /// Compact control strip docked flush above the composer input ONLY while
    /// this session holds an active virtual-screen lease on a paired Android phone.
    ///
    /// It wears the queued-message panel's shell — inset to the flat span above
    /// the composer's rounded corners, top corners rounded when standalone,
    /// bottom edge open — so it meets the input box on the same seam.
    pub(in crate::app) fn render_active_phone_control_strip(
        &self,
        session_id: Option<&VibexSessionId>,
        attached_below_extension: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let session_id = session_id?;
        let runtime = self.local_authority()?;
        let phone = runtime.phone();
        let lease = phone.active_lease_for_session(session_id.as_str())?;
        let device_info = phone
            .device_summaries()
            .into_iter()
            .find(|info| info.device_id == lease.device_id);
        let device_name = device_info
            .as_ref()
            .map(|info| info.display_name.clone())
            .unwrap_or_else(|| lease.device_id.clone());
        let app_label = device_info
            .as_ref()
            .and_then(|info| {
                info.foreground_app_label
                    .clone()
                    .or_else(|| info.foreground_package.clone())
            })
            .filter(|label| !label.is_empty());
        let state_label = match lease.control_state {
            vibex_phone::PhoneControlState::AiActive => {
                locale::text("AI controlling", "AI 控制中", "AI 控制中")
            }
            vibex_phone::PhoneControlState::AiThinking => {
                locale::text("AI thinking", "AI 思考中", "AI 思考中")
            }
            vibex_phone::PhoneControlState::UserTakeover => {
                locale::text("User takeover", "用户接管中", "用戶接管中")
            }
            vibex_phone::PhoneControlState::UserStopped => {
                locale::text("Stopped", "已急停", "已急停")
            }
            vibex_phone::PhoneControlState::Idle | vibex_phone::PhoneControlState::Unknown => {
                locale::text("Virtual screen active", "虚拟副屏运行中", "虛擬副屏運行中")
            }
        };
        let status_line = match app_label {
            Some(app) => format!("{device_name} · {app} · {state_label}"),
            None => format!("{device_name} · {state_label}"),
        };
        let stopped = lease.control_state == vibex_phone::PhoneControlState::UserStopped;
        let accent = match lease.control_state {
            vibex_phone::PhoneControlState::UserTakeover => cx.theme().success,
            vibex_phone::PhoneControlState::AiThinking => cx.theme().warning,
            vibex_phone::PhoneControlState::UserStopped => cx.theme().danger,
            _ => cx.theme().primary,
        };
        let release_device_id = lease.device_id.clone();
        let stop_device_id = lease.device_id;
        // Opening the panel is what starts the stream, so this button is the
        // reader's one consent to spend bandwidth on live frames.
        let preview_device_id = release_device_id.clone();
        let release_phone = Arc::clone(&phone);
        let stop_phone = phone;
        let entity = cx.weak_entity();
        let stop_entity = entity.clone();

        Some(
            h_flex()
                .id("active-phone-control-strip")
                .w_full()
                .min_w_0()
                .overflow_hidden()
                .flex_wrap()
                .flex_none()
                .min_h(px(COMPOSER_GOAL_BAR_HEIGHT))
                .items_center()
                .justify_between()
                .gap_2()
                .when(!attached_below_extension, |this| {
                    this.rounded_tl(px(COMPOSER_SURFACE_RADIUS))
                        .rounded_tr(px(COMPOSER_SURFACE_RADIUS))
                })
                .border_1()
                .border_b_0()
                .border_color(if stopped && !attached_below_extension {
                    cx.theme().danger.opacity(0.38)
                } else {
                    cx.theme().border
                })
                .bg(composer_queue_surface_background(cx.theme().is_dark()))
                .px_3()
                .py_1p5()
                .child(
                    h_flex()
                        .min_w(px(160.0))
                        .flex_1()
                        .items_center()
                        .gap_2()
                        .child(
                            Icon::default()
                                .path("icons/vibex/smartphone.svg")
                                .size(px(15.0))
                                .text_color(accent),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .font_medium()
                                .text_color(cx.theme().foreground)
                                .child(status_line),
                        ),
                )
                .child(
                    h_flex()
                        .flex_none()
                        .items_center()
                        .gap_1p5()
                        .child(
                            Button::new("active-phone-preview")
                                .xsmall()
                                .secondary()
                                .label(locale::text("Live view", "实时画面", "即時畫面"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_phone_panel(preview_device_id.clone(), cx);
                                })),
                        )
                        .child(
                            Button::new("active-phone-release")
                                .xsmall()
                                .secondary()
                                .label(locale::text("Release", "释放手机", "釋放手機"))
                                .on_click(move |_, _, cx| {
                                    let phone = Arc::clone(&release_phone);
                                    let device_id = release_device_id.clone();
                                    let entity = entity.clone();
                                    let runner = gpui_tokio::Tokio::spawn(cx, async move {
                                        let _ = phone.release_device(&device_id, false).await;
                                    });
                                    cx.spawn(async move |cx| {
                                        let _ = runner.await;
                                        let _ = entity.update(cx, |_, cx| cx.notify());
                                    })
                                    .detach();
                                }),
                        )
                        .child(
                            Button::new("active-phone-stop")
                                .xsmall()
                                .danger()
                                .label(locale::text("Stop control", "急停控制", "急停控制"))
                                .on_click(move |_, _, cx| {
                                    let phone = Arc::clone(&stop_phone);
                                    let device_id = stop_device_id.clone();
                                    let entity = stop_entity.clone();
                                    let runner = gpui_tokio::Tokio::spawn(cx, async move {
                                        let _ = phone.stop_device_control(&device_id).await;
                                    });
                                    cx.spawn(async move |cx| {
                                        let _ = runner.await;
                                        let _ = entity.update(cx, |_, cx| cx.notify());
                                    })
                                    .detach();
                                }),
                        ),
                )
                .into_any_element(),
        )
    }

    pub(in crate::app) fn timeline_disclosure_progress(
        &mut self,
        id: &str,
        open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> f32 {
        let target = if open { 1.0_f32 } else { 0.0 };
        let key = format!(
            "timeline-disclosure:{}:{id}",
            self.timeline
                .session_id
                .as_ref()
                .map(VibexSessionId::as_str)
                .unwrap_or("preview")
        );
        let progress = gpui_base::spring(
            SharedString::from(key),
            target,
            cx.theme().motion_tokens().spring_control,
            window,
            cx,
        )
        .clamp(0.0, 1.0);
        // The child Agent rail scrolls by itself, so its disclosures are no
        // reason to release or hang anything in the timeline it is drawn beside.
        if !self.rendering_child_agent_timeline() {
            let was_animating = self.timeline_disclosure_animating;
            self.timeline_disclosure_animating |= progress != target;
            if !was_animating
                && self.timeline_disclosure_animating
                && self.timeline_disclosure_settle_frames == 0
            {
                // Wake the owning `TimelineView` / pane view once when a
                // disclosure spring starts inside `TimelineSurfaceView` (e.g.
                // process auto-collapse on turn completion) so
                // `render_agent_workbench_for` drives the settle countdown and
                // clears `timeline_disclosure_animating` once the spring lands.
                self.notify_timeline_surfaces(cx);
            }
        }
        progress
    }

    pub(in crate::app) fn render_timeline_turn(
        &mut self,
        turn: &TimelineConversationTurn,
        turn_index: usize,
        is_first: bool,
        is_last: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let strings = self.strings();
        let reasoning_display_mode = self.ui_state.session.reasoning_display_mode;
        let runtime_hover_group: SharedString = format!("timeline-runtime-{}", turn.id).into();
        let execution_attribution = self.timeline_turn_execution_attribution(turn);
        let runtime_attribution = if let Some(attribution) = execution_attribution.as_ref() {
            Some(self.render_timeline_runtime_header(&turn.id, attribution.clone(), cx))
        } else {
            turn.runtime_attribution.as_ref().map(|attribution| {
                let attribution = runtime_attribution_line(attribution);
                let runtime_label = attribution
                    .split(" · ")
                    .skip(1)
                    .collect::<Vec<_>>()
                    .join(" · ");
                div()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground.opacity(0.80))
                    .child(if runtime_label.is_empty() {
                        attribution.clone()
                    } else {
                        runtime_label
                    })
                    .into_any_element()
            })
        };
        let process_expanded = timeline_turn_process_expanded(
            turn,
            self.timeline_process_expansion.get(&turn.id).copied(),
        );
        let process_reveal = self.timeline_disclosure_progress(
            &format!("process:{}", turn.id),
            process_expanded,
            window,
            cx,
        );
        let has_collapsible_process_rows = turn
            .process_rows
            .iter()
            .any(|row| row.kind != TimelineRowKind::UiSurface);
        let has_ui_surface_rows = turn
            .process_rows
            .iter()
            .any(|row| row.kind == TimelineRowKind::UiSurface);
        let process_collapsible = has_collapsible_process_rows
            && (timeline_turn_finished(turn) || timeline_turn_conclusion_row(turn).is_some());
        let process_toggle_id = turn.id.clone();
        // The fallback reads the attribution's own Agent label while the turn
        // has no row left to resolve an item from — the default display mode
        // drops a still-streaming reasoning row, and that row is often the
        // first attributed thing a turn produces. The label alone is not the
        // identity a mark is matched against: "DeepSeek Harness" does not
        // contain the `deepseek-harness` a label-less match looks for, so the
        // header drew the default robot until the thought settled. The
        // catalogue turns the label into the id/label/command/preset string,
        // exactly as the row path and the terminal's fold already do.
        let agent_identity = execution_attribution
            .as_ref()
            .map(|attribution| self.agent_identity_for_label(&attribution.agent_label))
            .or_else(|| {
                turn.runtime_attribution
                    .as_deref()
                    .and_then(|attribution| attribution.split(" · ").next())
                    .filter(|label| !label.is_empty())
                    .map(|label| self.agent_identity_for_label(label))
            });
        let render_header_agent_icon = |identity: &String| {
            div()
                .size(px(16.0))
                .flex_none()
                .child(runtime_agent_icon(identity))
                .into_any_element()
        };
        // A turn whose first row is not loaded yet is still arriving: the rows
        // the next read adds are older than the ones on screen, so its start
        // time — and the duration built from it — would move under the reader.
        // It reads as loading until the turn's own first row is here. A window
        // that was cut inside a turn carries where that row is, so it keeps the
        // header still without pulling the turn's tail in first.
        let leading_turn_incomplete =
            is_first && self.timeline_starts_mid_turn && self.timeline.leading_turn_start.is_none();
        let duration = format_compact_duration(
            turn.started_at_ms,
            timeline_turn_duration_end(timeline_turn_finished(turn), turn.ended_at_ms),
        );
        let header_label = if leading_turn_incomplete {
            strings.agent_turn_loading.to_string()
        } else {
            format!("{} {duration}", strings.agent_worked_for)
        };
        let header_label_element = if !timeline_turn_finished(turn)
            && !leading_turn_incomplete
            && !self.rendering_child_agent_timeline()
        {
            self.render_live_elapsed_duration_label(
                &turn.id,
                strings.agent_worked_for,
                turn.started_at_ms,
                &header_label,
                cx,
            )
        } else {
            header_label.clone().into_any_element()
        };
        let mut content = v_flex()
            .id(turn.id.clone())
            .w_full()
            .min_w_0()
            .gap_3()
            .when(!is_first, |this| this.pt_5())
            .pb_5();

        // Reactions are set explicitly by the Agent through vibex_react. The
        // row reads them from the hidden timeline notices, not from the turn
        // state, so the send and the answer timing no longer matter here.
        if let Some(user_row) = turn.user_row.as_ref() {
            let user_message = self.render_user_message_row(
                user_row,
                Some(&turn.id),
                UserMessageTurnState {
                    latest: is_last,
                    complete: turn.complete,
                },
                window,
                cx,
            );
            content = content.child(self.highlight_session_search_rows(
                std::slice::from_ref(user_row),
                user_message,
                cx,
            ));
        }

        let mut file_changes = if turn.complete && !self.rendering_child_agent_timeline() {
            self.render_turn_file_changes_card(turn, is_last, cx)
        } else {
            None
        };

        if !turn.process_rows.is_empty()
            || turn.conclusion_row.is_some()
            || !timeline_turn_finished(turn)
        {
            let mut response = v_flex()
                .w_full()
                .min_w_0()
                .gap_3()
                .group(runtime_hover_group.clone());
            let (process_session_id, process_child_session_id) =
                self.disclosure_click_session_target();
            let header_left = if process_collapsible {
                Button::new(format!("turn-process:{}", turn.id))
                    .small()
                    .ghost()
                    .compact()
                    .text_color(cx.theme().muted_foreground)
                    .accessibility_label(header_label.clone())
                    .tooltip(if process_expanded {
                        strings.agent_collapse_process
                    } else {
                        strings.agent_expand_process
                    })
                    .child(
                        h_flex()
                            .gap_2()
                            .when_some(agent_identity.as_ref(), |this, identity| {
                                this.child(render_header_agent_icon(identity))
                            })
                            .child(header_label_element)
                            .child(
                                Icon::new(if process_expanded {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronRight
                                })
                                .size_3p5(),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.run_timeline_disclosure_action(
                            process_session_id.as_ref(),
                            process_child_session_id.as_ref(),
                            cx,
                            |this, _| {
                                this.prepare_timeline_disclosure(
                                    Some(&process_toggle_id),
                                    !process_expanded,
                                );
                                this.timeline_process_expansion
                                    .insert(process_toggle_id.clone(), !process_expanded);
                            },
                        );
                    }))
                    .into_any_element()
            } else {
                h_flex()
                    .items_center()
                    .gap(px(6.0))
                    .py_1()
                    .text_color(cx.theme().muted_foreground)
                    .when_some(agent_identity.as_ref(), |this, identity| {
                        this.child(render_header_agent_icon(identity))
                    })
                    .child(header_label_element)
                    .into_any_element()
            };
            if !turn.process_rows.is_empty() || !timeline_turn_finished(turn) {
                response = response.child(
                    v_flex().w_full().min_w_0().child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .text_sm()
                            .child(header_left)
                            .when_some(runtime_attribution, |this, attribution| {
                                this.child(
                                    div()
                                        .min_w_0()
                                        .opacity(0.0)
                                        .group_hover(runtime_hover_group, |style| {
                                            style.opacity(1.0)
                                        })
                                        .child(attribution),
                                )
                            }),
                    ),
                );
            }
            let conclusion_row = timeline_turn_conclusion_row(turn);
            if !has_ui_surface_rows {
                if process_reveal > 0.0 && has_collapsible_process_rows {
                    let rows = self.render_timeline_process_rows(turn, turn_index, window, cx);
                    response = response.child(timeline_disclosure_body(
                        format!("process-body:{}", turn.id),
                        process_reveal,
                        v_flex()
                            .w_full()
                            .min_w_0()
                            .flex_none()
                            .gap_2()
                            .children(rows)
                            .into_any_element(),
                    ));
                }
                if let Some(conclusion_row) = conclusion_row {
                    let content_before_actions = file_changes.take();
                    let answer_metadata = (!self.rendering_child_agent_timeline())
                        .then(|| {
                            self.render_agent_answer_metadata(
                                turn,
                                conclusion_row,
                                execution_attribution.as_ref(),
                                cx,
                            )
                        })
                        .flatten();
                    response = response.child(self.render_timeline_row(
                        conclusion_row,
                        turn,
                        content_before_actions,
                        answer_metadata,
                        window,
                        cx,
                    ));
                }
            } else {
                let units = if process_reveal > 0.0 && has_collapsible_process_rows {
                    self.timeline_process_units(turn)
                } else {
                    Rc::new(Vec::new())
                };
                let segments =
                    timeline_turn_ui_segments(&turn.process_rows, &units, conclusion_row);
                for (segment_index, segment) in segments.into_iter().enumerate() {
                    match segment {
                        TimelineTurnUiSegment::ProcessUnits(range) => {
                            if process_reveal > 0.0 {
                                let rows = self.render_timeline_process_unit_range(
                                    turn,
                                    turn_index,
                                    units.clone(),
                                    range,
                                    window,
                                    cx,
                                );
                                if !rows.is_empty() {
                                    response = response.child(timeline_disclosure_body(
                                        format!("process-body:{}:{segment_index}", turn.id),
                                        process_reveal,
                                        v_flex()
                                            .w_full()
                                            .min_w_0()
                                            .flex_none()
                                            .gap_2()
                                            .children(rows)
                                            .into_any_element(),
                                    ));
                                }
                            }
                        }
                        TimelineTurnUiSegment::UiSurface(row_index) => {
                            if let Some(ui_row) = turn.process_rows.get(row_index) {
                                let card =
                                    self.render_timeline_row(ui_row, turn, None, None, window, cx);
                                response = response.child(self.highlight_session_search_rows(
                                    std::slice::from_ref(ui_row),
                                    card,
                                    cx,
                                ));
                            }
                        }
                        TimelineTurnUiSegment::Conclusion => {
                            if let Some(conclusion_row) = conclusion_row {
                                let content_before_actions = file_changes.take();
                                let answer_metadata = (!self.rendering_child_agent_timeline())
                                    .then(|| {
                                        self.render_agent_answer_metadata(
                                            turn,
                                            conclusion_row,
                                            execution_attribution.as_ref(),
                                            cx,
                                        )
                                    })
                                    .flatten();
                                response = response.child(self.render_timeline_row(
                                    conclusion_row,
                                    turn,
                                    content_before_actions,
                                    answer_metadata,
                                    window,
                                    cx,
                                ));
                            }
                        }
                    }
                }
            }
            if conclusion_row.is_none()
                && !timeline_turn_finished(turn)
                && !(reasoning_display_mode == ReasoningDisplayMode::Timeline
                    && turn
                        .process_rows
                        .iter()
                        .any(|row| row.kind == TimelineRowKind::Reasoning && row.streaming))
            {
                if reasoning_display_mode == ReasoningDisplayMode::LatestAtBottom
                    && let Some(reasoning) = turn.live_status.as_deref()
                {
                    response =
                        response.child(self.render_live_reasoning(turn, reasoning, window, cx));
                } else {
                    // The row draws the runtime's live words, bounded, and
                    // wears the ellipsis of work still arriving — the
                    // information bar above the composer states the fixed
                    // phase word instead, so the two surfaces are apart on
                    // purpose. The unbounded text is what the hover reads: a
                    // cut activity line is the one thing a reader wants the
                    // rest of.
                    let pending_text = agent_live_progress_text(turn, self.resolved_locale());
                    let pending_label =
                        agent_progress_label(&pending_text, strings.agent_pending_response);
                    let pending_tooltip =
                        agent_progress_tooltip(&pending_text, strings.agent_pending_response);
                    let live = self.borrowed_session_turn_is_live();
                    response = response.child(render_agent_thinking_indicator(
                        &turn.id,
                        &pending_label,
                        Some(&pending_tooltip),
                        live,
                        self.live_label_frame_gate.animating(),
                        cx,
                    ));
                }
            }
            content = content.child(response);
        }

        if let Some(file_changes) = file_changes {
            content = content.child(file_changes);
        }

        let fork_sequence = turn
            .conclusion_row
            .as_ref()
            .map(|row| row.last_sequence)
            .or_else(|| turn.process_rows.last().map(|row| row.last_sequence))
            .or_else(|| turn.user_row.as_ref().map(|row| row.last_sequence))
            .unwrap_or(0);
        let menu_entity = cx.weak_entity();
        let menu_context = TurnMenuContext {
            turn_id: turn.id.clone(),
            session_id: self.timeline.session_id.clone(),
            fork_sequence,
            process_collapsible,
            process_expanded,
            row_is_live_view: self.timeline.session_id.as_ref() == self.view_session_id.as_ref(),
            fork_disabled: self.agent_action_pending
                || self.fork_session_pending
                || self.timeline.needs_authoritative_refetch,
        };
        // The child Agent rail reads a transcript that is not the borrowed view,
        // so its turn commands would copy or toggle the focused session's turn.
        // The rail keeps the per-message copy and quote menus instead.
        if self.rendering_child_agent_timeline() {
            return content.into_any_element();
        }
        content
            .context_menu(move |menu, _, cx| {
                let Some(entity) = menu_entity.upgrade() else {
                    return menu;
                };
                entity.update(cx, |this, _| {
                    this.build_turn_context_menu(menu, menu_entity.clone(), menu_context.clone())
                })
            })
            .into_any_element()
    }

    pub(in crate::app) fn render_turn_file_changes_card(
        &mut self,
        turn: &TimelineConversationTurn,
        is_latest_turn: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        // The card belongs to the conversation being rendered, so it resolves
        // its workspace from that view's session: a group pane must not show
        // the focused pane's checkout.
        let session = self.view_session()?.clone();
        let mut summary = self.agent_turn_file_changes_cached(turn).as_ref().clone();
        if summary.files.is_empty() {
            return None;
        }
        if is_latest_turn
            && let Some(status) = self.code_git_status_snapshot.borrow().as_deref()
            && status.workspace_id == session.workspace_id
        {
            apply_git_status_to_turn_file_changes(&mut summary, status);
        }

        let expanded = self
            .timeline_file_changes_expansion
            .get(&turn.id)
            .copied()
            .unwrap_or(false);
        let visible_count = if expanded {
            summary.files.len()
        } else {
            summary.files.len().min(TURN_FILE_CHANGES_VISIBLE_COUNT)
        };
        let remaining_count = summary.files.len().saturating_sub(visible_count);
        let total_added = summary
            .files
            .iter()
            .map(|file| file.added_lines)
            .sum::<usize>();
        let total_removed = summary
            .files
            .iter()
            .map(|file| file.removed_lines)
            .sum::<usize>();
        let first_review = summary.files.iter().find_map(|file| {
            file.review_path
                .clone()
                .map(|path| (path, file.review_staged))
        });
        let card_bg = theme::semantic_color("card", cx.theme().is_dark());
        let title = format!(
            "{} {}",
            summary.files.len(),
            locale::text("files changed", "个文件变更", "個檔案變更")
        );
        let mut rows = v_flex().w_full().min_w_0();
        for (index, file) in summary.files.iter().take(visible_count).enumerate() {
            let review = file
                .review_path
                .clone()
                .map(|path| (path, file.review_staged));
            let row_id = format!("turn-file-change:{}:{index}", turn.id);
            let mut row = h_flex()
                .id(row_id)
                .w_full()
                .min_w_0()
                .h(px(36.0))
                .flex_none()
                .items_center()
                .gap_2()
                .px_3()
                .border_t_1()
                .border_color(cx.theme().border.opacity(0.72))
                .child(
                    Icon::default()
                        .path("icons/vibex/file-text.svg")
                        .size(px(14.0))
                        .flex_none()
                        .text_color(cx.theme().muted_foreground),
                )
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .text_sm()
                        .font_family(cx.theme().mono_font_family.clone())
                        .font_weight(code_font_weight(cx))
                        .child(file.display_path.clone()),
                )
                .when(file.removed_lines > 0, |this| {
                    this.child(
                        div()
                            .flex_none()
                            .text_xs()
                            .font_family(cx.theme().mono_font_family.clone())
                            .font_weight(code_font_weight(cx))
                            .text_color(cx.theme().danger)
                            .child(format!("-{}", file.removed_lines)),
                    )
                })
                .when(file.added_lines > 0, |this| {
                    this.child(
                        div()
                            .flex_none()
                            .text_xs()
                            .font_family(cx.theme().mono_font_family.clone())
                            .font_weight(code_font_weight(cx))
                            .text_color(cx.theme().success)
                            .child(format!("+{}", file.added_lines)),
                    )
                });
            if let Some((path, staged)) = review {
                let tooltip_text = locale::text("Review this file", "审查此文件", "檢閱此檔案");
                let aria_label = format!("{tooltip_text}: {}", file.display_path);
                row = row
                    .cursor_pointer()
                    .focusable()
                    .tab_stop(true)
                    .role(Role::Button)
                    .aria_label(aria_label)
                    .hover(|style| style.bg(cx.theme().muted.opacity(0.32)))
                    .focus_visible(|style| style.bg(cx.theme().muted.opacity(0.40)))
                    .tooltip(move |window, cx| Tooltip::new(tooltip_text).build(window, cx))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.review_turn_file_changes(path.clone(), staged, window, cx)
                    }));
            }
            rows = rows.child(row);
        }

        let turn_id = turn.id.clone();
        let (file_changes_session_id, file_changes_child_session_id) =
            self.disclosure_click_session_target();
        let resolved_locale = self.resolved_locale();
        let disclosure = (summary.files.len() > TURN_FILE_CHANGES_VISIBLE_COUNT).then(|| {
            let label = if expanded {
                locale::text("Show fewer", "收起", "收合").to_string()
            } else {
                match resolved_locale {
                    locale::ResolvedLocale::En => {
                        format!("Show {remaining_count} more files")
                    }
                    locale::ResolvedLocale::ZhCn => {
                        format!("再显示 {remaining_count} 个文件")
                    }
                    locale::ResolvedLocale::ZhTw => {
                        format!("再顯示 {remaining_count} 個檔案")
                    }
                    _ => {
                        format!("Show {remaining_count} more files")
                    }
                }
            };
            Button::new(format!("toggle-turn-file-changes:{}", turn.id))
                .small()
                .ghost()
                .compact()
                .icon(if expanded {
                    IconName::ChevronUp
                } else {
                    IconName::ChevronDown
                })
                .label(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.run_timeline_disclosure_action(
                        file_changes_session_id.as_ref(),
                        file_changes_child_session_id.as_ref(),
                        cx,
                        |this, _| {
                            this.prepare_timeline_disclosure(Some(&turn_id), !expanded);
                            this.timeline_file_changes_expansion
                                .insert(turn_id.clone(), !expanded);
                        },
                    );
                }))
        });
        let has_disclosure = disclosure.is_some();
        let review_button = {
            let review = first_review.clone();
            Button::new(format!("review-turn-file-changes:{}", turn.id))
                .small()
                .primary()
                .icon(IconName::Eye)
                .label(locale::text("Review", "审查", "檢閱"))
                .disabled(review.is_none())
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some((path, staged)) = review.as_ref() {
                        this.review_turn_file_changes(path.clone(), *staged, window, cx);
                    }
                }))
        };
        Some(
            v_flex()
                .id(format!("turn-file-changes-card:{}", turn.id))
                .w_full()
                .min_w_0()
                .flex_none()
                .overflow_hidden()
                .rounded_lg()
                .border_1()
                .border_color(cx.theme().border)
                .bg(card_bg.opacity(0.72))
                .child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .h(px(42.0))
                        .flex_none()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .child(
                            Icon::new(IconName::File)
                                .size(px(15.0))
                                .flex_none()
                                .text_color(cx.theme().muted_foreground),
                        )
                        .child(div().min_w_0().flex_1().font_medium().child(title))
                        .when(total_removed > 0, |this| {
                            this.child(
                                div()
                                    .flex_none()
                                    .text_xs()
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .font_weight(code_font_weight(cx))
                                    .text_color(cx.theme().danger)
                                    .child(format!("-{total_removed}")),
                            )
                        })
                        .when(total_added > 0, |this| {
                            this.child(
                                div()
                                    .flex_none()
                                    .text_xs()
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .font_weight(code_font_weight(cx))
                                    .text_color(cx.theme().success)
                                    .child(format!("+{total_added}")),
                            )
                        }),
                )
                .child(rows)
                .child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .h(px(42.0))
                        .flex_none()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .px_2()
                        .border_t_1()
                        .border_color(cx.theme().border.opacity(0.72))
                        .when_some(disclosure, |this, disclosure| this.child(disclosure))
                        .when(!has_disclosure, |this| this.child(div().flex_1()))
                        .child(h_flex().items_center().gap_2().child(review_button)),
                )
                .into_any_element(),
        )
    }

    pub(in crate::app) fn review_turn_file_changes(
        &mut self,
        path: String,
        staged: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.selected_session().cloned() else {
            return;
        };
        let git_available = self.selected_session_supports_git();
        let review_ready = if let Some(backend) = self.backend.clone() {
            let workspace_id = session.workspace_id.clone();
            self.ui_state.workbench.selected_workspace_id = Some(workspace_id.as_str().to_string());
            let state_owner = self.workspace_state_owner(&session);
            self.switch_workspace_layout_owner(Some(state_owner.clone()), cx);
            let review_ready = self.code_workbench.update(cx, |workbench, cx| {
                workbench.sync_workspace(
                    backend,
                    workspace_id.clone(),
                    std::path::PathBuf::from(session.workspace_root),
                    Some(state_owner),
                    cx,
                );
                if !workbench.workspace_is_active(&workspace_id) {
                    return false;
                }
                if git_available && workbench.git_repository_available() {
                    workbench.open_diff(GitSelectionKey { path, staged }, cx);
                } else {
                    workbench.open_file(path, false, window, cx);
                }
                true
            });
            self.queue_ui_state();
            review_ready
        } else {
            false
        };
        if review_ready {
            self.reveal_code_preview(cx);
        }
    }

    pub(in crate::app) fn timeline_turn_execution_attribution(
        &self,
        turn: &TimelineConversationTurn,
    ) -> Option<vibex_core::TurnExecutionAttributionView> {
        turn.runtime_attribution.as_ref()?;
        turn.process_rows
            .iter()
            .chain(turn.conclusion_row.iter())
            .find_map(|row| {
                self.timeline_row_latest_item(row)
                    .and_then(|item| item.execution_attribution.as_ref())
            })
            .cloned()
    }

    pub(in crate::app) fn render_timeline_runtime_header(
        &self,
        turn_id: &str,
        attribution: vibex_core::TurnExecutionAttributionView,
        cx: &App,
    ) -> AnyElement {
        let text_color = cx.theme().muted_foreground.opacity(0.80);
        let runtime_label = format!(
            "{} · {}",
            runtime_attribution_auth_label(&attribution),
            attribution.model_label
        );
        div()
            .id(SharedString::from(format!("turn-runtime:{turn_id}")))
            .min_w_0()
            .truncate()
            .text_xs()
            .text_color(text_color)
            .child(runtime_label)
            .into_any_element()
    }

    pub(in crate::app) fn agent_identity_for_label(&self, agent_label: &str) -> String {
        self.agent_snapshots
            .iter()
            .find(|agent| agent.label == agent_label)
            .map(agent_brand_identity)
            .unwrap_or_else(|| agent_label.to_string())
    }

    /// The brand identity behind one delegation suggestion row.
    ///
    /// The row is not a generic `Reference`: it names a collaborator, so it
    /// draws that Agent's own mark. The stable metadata key is preferred; the
    /// id shape and the visible label are fallbacks for an authority that
    /// predates the key.
    pub(in crate::app) fn composer_suggestion_agent_identity(
        &self,
        entry: &AgentCommandEntry,
    ) -> Option<String> {
        if !composer_suggestion_is_agent(entry) {
            return None;
        }
        let metadata_agent = entry
            .metadata
            .iter()
            .find(|metadata| metadata.key == vibex_desktop_runtime::COMPOSER_AGENT_REFERENCE_KEY)
            .and_then(|metadata| AgentId::parse(&metadata.value).ok());
        let id_agent = entry
            .id
            .strip_prefix("reference:agent:")
            .or_else(|| entry.id.strip_prefix("delegate-now:"))
            .and_then(|rest| rest.split(':').next())
            .and_then(|id| AgentId::parse(id).ok());
        if let Some(agent_id) = metadata_agent.or(id_agent)
            && let Some(agent) = self
                .agent_snapshots
                .iter()
                .find(|agent| agent.id == agent_id)
        {
            return Some(agent_brand_identity(agent));
        }
        let label = entry
            .label
            .trim_start_matches('@')
            .strip_prefix("Delegate now to ")
            .unwrap_or(entry.label.trim_start_matches('@'));
        Some(self.agent_identity_for_label(label))
    }

    /// Agent label → brand identity, for the inline `@Agent` chips.
    ///
    /// The chip renderer is a `'static` closure on the textarea, so it cannot
    /// read the live snapshot list; this is the small owned map it carries
    /// instead. Labels are unique in the Agent catalogue.
    pub(in crate::app) fn composer_agent_token_identities(&self) -> Vec<(String, String)> {
        self.agent_snapshots
            .iter()
            .map(|agent| (agent.label.clone(), agent_brand_identity(agent)))
            .collect()
    }

    /// Bot id, display name, and avatar for inline `@Bot` composer tokens.
    pub(in crate::app) fn composer_bot_token_avatars(
        &self,
    ) -> Vec<(String, String, vibex_core::BotAvatar)> {
        self.bot_shell
            .bots
            .iter()
            .map(|bot| {
                (
                    bot.id.as_str().to_string(),
                    bot.name.clone(),
                    bot.avatar.clone(),
                )
            })
            .collect()
    }

    /// The `Mention | Delegate` half of one collaborator row.
    ///
    /// The row itself is the reference; this control owns the direct hand-off.
    /// Only the selected row shows a filled half, so the list does not read as
    /// a column of toggles. Clicking a half applies that half immediately and
    /// stops the row's own click from also firing.
    pub(in crate::app) fn composer_delegation_action_control(
        &self,
        target: ComposerTarget,
        entry: &AgentCommandEntry,
        selected: bool,
        active: ComposerDelegationAction,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active = selected.then_some(active);
        let active_bg = if selected {
            cx.theme().accent_foreground.opacity(0.18)
        } else {
            cx.theme().muted
        };
        let active_fg = if selected {
            cx.theme().accent_foreground
        } else {
            cx.theme().popover_foreground
        };
        let idle_fg = if selected {
            cx.theme().accent_foreground.opacity(0.72)
        } else {
            cx.theme().muted_foreground
        };
        let border = if selected {
            cx.theme().accent_foreground.opacity(0.28)
        } else {
            cx.theme().border.opacity(0.6)
        };
        let suggestion_session_id = (target == ComposerTarget::Session)
            .then(|| self.view_session_id.clone())
            .flatten();
        let reference_session_id = suggestion_session_id.clone();
        let delegate_session_id = suggestion_session_id;
        let reference_entry = entry.clone();
        let delegate_entry = entry.clone();
        let reference = div()
            .id(format!(
                "composer-suggestion-delegation-reference:{}",
                entry.id
            ))
            .debug_selector(|| "composer-suggestion-delegation-reference".to_string())
            .flex()
            .h(px(24.0))
            .items_center()
            .px_2()
            .text_xs()
            .cursor_pointer()
            .when(
                active == Some(ComposerDelegationAction::Reference),
                |this| this.bg(active_bg).text_color(active_fg),
            )
            .when(
                active != Some(ComposerDelegationAction::Reference),
                |this| {
                    this.text_color(idle_fg)
                        .hover(|this| this.text_color(active_fg))
                },
            )
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                if target == ComposerTarget::Session {
                    this.with_session_view_for_render(reference_session_id.as_ref(), |this| {
                        this.apply_suggestion(
                            target,
                            reference_entry.clone(),
                            ComposerDelegationAction::Reference,
                            window,
                            cx,
                        );
                    });
                } else {
                    this.apply_suggestion(
                        target,
                        reference_entry.clone(),
                        ComposerDelegationAction::Reference,
                        window,
                        cx,
                    );
                }
                cx.stop_propagation();
            }))
            .child(locale::text("Mention", "引用", "引用"));
        let delegate = div()
            .id(format!(
                "composer-suggestion-delegation-delegate:{}",
                entry.id
            ))
            .debug_selector(|| "composer-suggestion-delegation-delegate".to_string())
            .flex()
            .h(px(24.0))
            .items_center()
            .px_2()
            .border_l_1()
            .border_color(border)
            .text_xs()
            .cursor_pointer()
            .when(active == Some(ComposerDelegationAction::Delegate), |this| {
                this.bg(active_bg).text_color(active_fg)
            })
            .when(active != Some(ComposerDelegationAction::Delegate), |this| {
                this.text_color(idle_fg)
                    .hover(|this| this.text_color(active_fg))
            })
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                if target == ComposerTarget::Session {
                    this.with_session_view_for_render(delegate_session_id.as_ref(), |this| {
                        this.apply_suggestion(
                            target,
                            delegate_entry.clone(),
                            ComposerDelegationAction::Delegate,
                            window,
                            cx,
                        );
                    });
                } else {
                    this.apply_suggestion(
                        target,
                        delegate_entry.clone(),
                        ComposerDelegationAction::Delegate,
                        window,
                        cx,
                    );
                }
                cx.stop_propagation();
            }))
            .child(locale::text("Delegate", "委派", "委派"));
        h_flex()
            .id(format!("composer-suggestion-delegation:{}", entry.id))
            .debug_selector(|| "composer-suggestion-delegation".to_string())
            .flex_none()
            .items_center()
            .overflow_hidden()
            .rounded(px(6.0))
            .border_1()
            .border_color(border)
            .child(reference)
            .child(delegate)
            .into_any_element()
    }

    pub(in crate::app) fn render_agent_answer_metadata(
        &self,
        turn: &TimelineConversationTurn,
        row: &TimelineRow,
        attribution: Option<&vibex_core::TurnExecutionAttributionView>,
        cx: &App,
    ) -> Option<AnyElement> {
        if !turn.complete || row.kind != TimelineRowKind::AgentMessage || row.body.trim().is_empty()
        {
            return None;
        }
        let turn_usage = self.session_turn_usage_map.get(&turn.id);
        let token_usage_chip = turn_usage.and_then(|usage| {
            crate::turn_token_usage::render_completed_turn_token_usage(
                &row.id,
                usage,
                self.resolved_locale(),
                cx,
            )
        });
        if attribution.is_none() && token_usage_chip.is_none() {
            return None;
        }
        let muted_foreground = cx.theme().muted_foreground;
        let duration = format_compact_duration(
            turn.started_at_ms,
            timeline_turn_duration_end(timeline_turn_finished(turn), turn.ended_at_ms),
        );
        let mut metadata = h_flex()
            .id(SharedString::from(format!(
                "agent-answer-metadata:{}",
                row.id
            )))
            .w_full()
            .min_w_0()
            .items_center()
            .gap_2()
            .text_xs()
            .text_color(muted_foreground);
        if let Some(attribution) = attribution {
            let agent_identity = self.agent_identity_for_label(&attribution.agent_label);
            let runtime_label = format!(
                "{} · {}",
                runtime_attribution_auth_label(attribution),
                attribution.model_label
            );
            let tooltip_label = attribution.agent_label.clone();
            metadata = metadata
                .child(
                    div()
                        .id(SharedString::from(format!("agent-answer-logo:{}", row.id)))
                        .size(px(16.0))
                        .flex_none()
                        .child(runtime_agent_icon(&agent_identity))
                        .tooltip(move |window, cx| {
                            Tooltip::new(tooltip_label.clone()).build(window, cx)
                        }),
                )
                .child(div().min_w_0().truncate().child(runtime_label));
        }
        Some(
            metadata
                .child(Icon::default().path("icons/vibex/clock.svg").size(px(14.0)))
                .child(div().flex_none().child(duration))
                .when_some(token_usage_chip, |this, chip| this.child(chip))
                .into_any_element(),
        )
    }

    pub(in crate::app) fn render_timeline_process_rows(
        &mut self,
        turn: &TimelineConversationTurn,
        turn_index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let units = self.timeline_process_units(turn);
        if units.is_empty() {
            return Vec::new();
        }
        // A short section, and every child-agent preview, lays out in flow
        // where the measured height is always the real one; once either unit
        // count or combined height crosses the flow budget, windowing takes
        // over so off-screen cards are not rebuilt every frame.
        if self.rendering_child_agent_timeline()
            || !self.timeline_process_units_exceed_flow_budget(&units)
        {
            return units
                .iter()
                .map(|unit| self.render_timeline_process_unit(turn, unit, window, cx))
                .collect();
        }
        let (sizes, origins) = self.timeline_process_run_layout(&units);
        let total_height = origins
            .last()
            .zip(sizes.last())
            .map(|(origin, size)| *origin + *size)
            .unwrap_or_default();
        let pinned_unit = self.timeline_process_pinned_unit(turn, &units);
        let turn_id = turn.id.clone();
        let entity = cx.weak_entity();
        // The run builds its units during prepaint, after this render has
        // returned, so it resolves the turn from the same projection the
        // virtual list is rendering rather than borrowing it here.
        let turns = self.conversation_turns_render_cache.clone();
        let build_units = units.clone();
        let build_entity = entity.clone();
        // The units are built during prepaint too, so they carry the session
        // that owns them and borrow that view back while they render and while
        // the run records what they measured. A run that measured itself
        // against the focused pane's view never converged: its units kept the
        // first estimates, and the slack they left painted as a blank band.
        let run_session_id = self.timeline.session_id.clone();
        let build_session_id = run_session_id.clone();
        vec![
            TimelineProcessRun {
                units,
                origins,
                total_height,
                pinned_unit,
                hangs_from_bottom: self.timeline_rows_hang_from_bottom(),
                session_id: run_session_id,
                entity,
                build_unit: Box::new(move |index, window, cx| {
                    let turn = turns
                        .borrow()
                        .get(turn_index)
                        .cloned()
                        .filter(|turn| turn.id == turn_id);
                    let (Some(turn), Some(unit)) = (turn, build_units.get(index)) else {
                        return Empty.into_any_element();
                    };
                    build_entity
                        .update(cx, |this, cx| {
                            this.with_session_view_for_render(build_session_id.as_ref(), |this| {
                                this.render_timeline_process_unit(&turn, unit, window, cx)
                            })
                        })
                        .unwrap_or_else(|_| Empty.into_any_element())
                }),
            }
            .into_any_element(),
        ]
    }

    pub(in crate::app) fn command_permission_rows_are_linked(
        &self,
        command_row: &TimelineRow,
        permission_row: &TimelineRow,
    ) -> bool {
        command_row.kind == TimelineRowKind::Command
            && permission_row.kind == TimelineRowKind::PermissionRequest
            && command_row.turn_id.is_some()
            && command_row.turn_id == permission_row.turn_id
            && self
                .permission_request_ref_for_row(permission_row)
                .is_some_and(|request| {
                    request.risk_category == vibex_core::PermissionRiskCategory::Command
                })
    }

    pub(in crate::app) fn render_timeline_process_unit_range(
        &mut self,
        turn: &TimelineConversationTurn,
        turn_index: usize,
        units: Rc<Vec<TimelineProcessUnit>>,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(slice) = units.get(range) else {
            return Vec::new();
        };
        if slice.is_empty() {
            return Vec::new();
        }
        if self.rendering_child_agent_timeline()
            || !self.timeline_process_units_exceed_flow_budget(slice)
        {
            return slice
                .iter()
                .map(|unit| self.render_timeline_process_unit(turn, unit, window, cx))
                .collect();
        }
        let segment_units = Rc::new(slice.to_vec());
        let (sizes, origins) = self.timeline_process_run_layout(&segment_units);
        let total_height = origins
            .last()
            .zip(sizes.last())
            .map(|(origin, size)| *origin + *size)
            .unwrap_or_default();
        let pinned_unit = self.timeline_process_pinned_unit(turn, &segment_units);
        let turn_id = turn.id.clone();
        let entity = cx.weak_entity();
        let turns = self.conversation_turns_render_cache.clone();
        let build_units = segment_units.clone();
        let build_entity = entity.clone();
        let run_session_id = self.timeline.session_id.clone();
        let build_session_id = run_session_id.clone();
        vec![
            TimelineProcessRun {
                units: segment_units,
                origins,
                total_height,
                pinned_unit,
                hangs_from_bottom: self.timeline_rows_hang_from_bottom(),
                session_id: run_session_id,
                entity,
                build_unit: Box::new(move |index, window, cx| {
                    let turn = turns
                        .borrow()
                        .get(turn_index)
                        .cloned()
                        .filter(|turn| turn.id == turn_id);
                    let (Some(turn), Some(unit)) = (turn, build_units.get(index)) else {
                        return Empty.into_any_element();
                    };
                    build_entity
                        .update(cx, |this, cx| {
                            this.with_session_view_for_render(build_session_id.as_ref(), |this| {
                                this.render_timeline_process_unit(&turn, unit, window, cx)
                            })
                        })
                        .unwrap_or_else(|_| Empty.into_any_element())
                }),
            }
            .into_any_element(),
        ]
    }

    pub(in crate::app) fn permission_request_for_row(
        &self,
        row: &TimelineRow,
    ) -> Option<vibex_core::PermissionRequest> {
        self.permission_request_ref_for_row(row).cloned()
    }

    /// The borrowed form of [`Self::permission_request_for_row`], for callers
    /// that only read the request.
    ///
    /// The command/permission pairing check runs once per process row on every
    /// frame, and a request payload carries its prompt and options, so a clone
    /// there is per-frame traffic the check never needs.
    pub(in crate::app) fn permission_request_ref_for_row(
        &self,
        row: &TimelineRow,
    ) -> Option<&vibex_core::PermissionRequest> {
        self.timeline_row_latest_item(row)
            .and_then(|item| match &item.payload {
                vibex_core::TimelinePayload::PermissionRequest(request) => Some(request),
                _ => None,
            })
    }

    pub(in crate::app) fn elicitation_request_for_row(
        &self,
        row: &TimelineRow,
    ) -> Option<ElicitationRequest> {
        self.timeline_row_latest_item(row)
            .and_then(|item| match &item.payload {
                vibex_core::TimelinePayload::ElicitationRequest(request) => Some(request.clone()),
                _ => None,
            })
    }

    /// The durable resolution that settled `request_id`, if the session kept one.
    ///
    /// A resolution is its own timeline item rather than a rewrite of the
    /// request, so a settled row has to read the answers back from here. The
    /// scan runs backwards and only for settled elicitation rows — a handful per
    /// session — which keeps it off the hot path for ordinary rows.
    pub(in crate::app) fn elicitation_resolution_for_request(
        &self,
        request_id: &str,
    ) -> Option<vibex_core::ElicitationResolution> {
        self.active_timeline()
            .items
            .iter()
            .rev()
            .find_map(|item| match &item.payload {
                TimelinePayload::ElicitationResolution(resolution)
                    if resolution.request_id.as_str() == request_id =>
                {
                    Some(resolution.clone())
                }
                _ => None,
            })
    }

    pub(in crate::app) fn render_child_agent_status_badge(
        status: vibex_core::ToolCallStatus,
    ) -> AnyElement {
        let (label, color) = match status {
            vibex_core::ToolCallStatus::Started => ("Starting", ColorName::Amber),
            vibex_core::ToolCallStatus::Progress => ("Working", ColorName::Amber),
            vibex_core::ToolCallStatus::Completed => ("Completed", ColorName::Green),
            vibex_core::ToolCallStatus::Failed => ("Failed", ColorName::Red),
        };
        Tag::color(color)
            .xsmall()
            .rounded(px(5.0))
            .child(label)
            .into_any_element()
    }

    pub(in crate::app) fn child_agent_session_label(&self, session_id: &VibexSessionId) -> String {
        self.child_agent_timelines
            .get(session_id.as_str())
            .and_then(|state| state.session.as_ref())
            .map(|session| session.title.clone())
            .filter(|title| !title.trim().is_empty())
            .unwrap_or_else(|| {
                let suffix = session_id
                    .as_str()
                    .chars()
                    .rev()
                    .take(8)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect::<String>();
                format!("Child Agent {suffix}")
            })
    }

    /// [`subagent_card_facts`] for a card, read once per change of the card's
    /// rows rather than once per frame: it parses the launching call's input.
    pub(in crate::app) fn claude_subagent_card_facts(
        &mut self,
        row: &TimelineRow,
        nested: &[TimelineRow],
    ) -> SubagentCardFacts {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.child_agent_render_session
            .as_ref()
            .map(VibexSessionId::as_str)
            .hash(&mut hasher);
        row.last_sequence.hash(&mut hasher);
        nested.len().hash(&mut hasher);
        for nested in nested {
            nested.id.hash(&mut hasher);
            nested.last_sequence.hash(&mut hasher);
        }
        let signature = hasher.finish();
        if let Some((cached, facts)) = self.claude_subagent_card_facts_cache.get(&row.id)
            && *cached == signature
        {
            return facts.clone();
        }
        let facts = subagent_card_facts(row, &self.active_timeline().items, nested);
        if self.claude_subagent_card_facts_cache.len() >= CLAUDE_SUBAGENT_CARD_FACTS_CACHE_LIMIT {
            self.claude_subagent_card_facts_cache.clear();
        }
        self.claude_subagent_card_facts_cache
            .insert(row.id.clone(), (signature, facts.clone()));
        facts
    }

    /// One Claude Code subagent as a card: its type and task, its status, and
    /// either its current step (while it works) or its totals (once done). The
    /// rows it produced open under it; collapsed by default, like the CLI.
    pub(in crate::app) fn render_claude_subagent_card(
        &mut self,
        row: &TimelineRow,
        turn: &TimelineConversationTurn,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let subagent_ref = row.subagent_ref.clone().unwrap_or_default();
        let nested = turn
            .subagent_rows
            .get(&subagent_ref)
            .cloned()
            .unwrap_or_default();
        let facts = self.claude_subagent_card_facts(row, &nested);
        let expanded = self.timeline_subagent_card_expanded(&subagent_ref);
        let status = if row.failed {
            vibex_core::ToolCallStatus::Failed
        } else if row.streaming && !timeline_turn_finished(turn) {
            vibex_core::ToolCallStatus::Progress
        } else {
            vibex_core::ToolCallStatus::Completed
        };
        let title = match (facts.subagent_type.as_deref(), facts.description.as_deref()) {
            (Some(kind), Some(description)) => format!("{kind} · {description}"),
            (Some(kind), None) => kind.to_string(),
            (None, Some(description)) => description.to_string(),
            (None, None) => locale::text("Subagent", "子代理", "子代理").to_string(),
        };
        let mut facts_line = Vec::<String>::new();
        if status == vibex_core::ToolCallStatus::Progress {
            if let Some(step) = facts.current_step.as_ref() {
                facts_line.push(step.clone());
            }
            if facts.nested_tool_count > 0 {
                facts_line.push(locale::text_filled(
                    "{count} tool uses",
                    "{count} 次工具调用",
                    "{count} 次工具呼叫",
                    &[("count", facts.nested_tool_count.to_string())],
                ));
            }
        } else {
            let tool_uses = facts
                .tool_use_count
                .map(|count| count as usize)
                .unwrap_or(facts.nested_tool_count);
            if tool_uses > 0 {
                facts_line.push(locale::text_filled(
                    "{count} tool uses",
                    "{count} 次工具调用",
                    "{count} 次工具呼叫",
                    &[("count", tool_uses.to_string())],
                ));
            }
            if let Some(tokens) = facts.total_tokens {
                facts_line.push(format!(
                    "{} {}",
                    format_compact_tokens(tokens),
                    locale::text("tokens", "tokens", "tokens")
                ));
            }
            if let Some(duration_ms) = facts.duration_ms {
                facts_line.push(format_compact_duration(
                    0,
                    Some(i64::try_from(duration_ms).unwrap_or(i64::MAX)),
                ));
            }
        }
        let card_id = format!("claude-subagent-card:{}", row.id);
        let toggle_key = timeline_subagent_card_key(&subagent_ref);
        let toggle_turn_id = turn.id.clone();
        let (click_session_id, click_child_session_id) = self.disclosure_click_session_target();
        let header = h_flex()
            .w_full()
            .min_w_0()
            .items_center()
            .gap_1()
            .child(
                Button::new(format!("{card_id}:toggle"))
                    .ghost()
                    .w_7()
                    .px_0()
                    .icon(if expanded {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    })
                    .tooltip(if expanded {
                        locale::text("Collapse subagent", "收起子代理", "收起子代理")
                    } else {
                        locale::text("Expand subagent", "展开子代理", "展開子代理")
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        // Through the disclosure path, so the turn's cached
                        // view and measured heights let go of the old shape.
                        this.run_timeline_disclosure_action(
                            click_session_id.as_ref(),
                            click_child_session_id.as_ref(),
                            cx,
                            |this, _| {
                                this.set_timeline_disclosure(
                                    toggle_key.clone(),
                                    Some(&toggle_turn_id),
                                    !expanded,
                                );
                            },
                        );
                    })),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_sm()
                    .font_medium()
                    .child(title),
            )
            .child(Self::render_child_agent_status_badge(status));
        let mut details = v_flex().min_w_0().flex_1().gap_1().child(header);
        if !facts_line.is_empty() {
            details = details.child(
                div()
                    .w_full()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(facts_line.join(" · ")),
            );
        }
        // The projection only nests acyclic chains within the limit; the guard
        // keeps a card from recursing past it whatever it is handed.
        if expanded && self.claude_subagent_card_depth < SUBAGENT_NESTING_LIMIT {
            self.claude_subagent_card_depth += 1;
            let children = nested
                .iter()
                .map(|child| self.render_timeline_row(child, turn, None, None, window, cx))
                .collect::<Vec<_>>();
            self.claude_subagent_card_depth -= 1;
            details = details.child(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .pt_1()
                    .gap_2()
                    .children(children),
            );
        }
        h_flex()
            .id(card_id)
            .w_full()
            .min_w_0()
            .items_stretch()
            .gap_2()
            .py_1()
            .child(
                v_flex()
                    .w(px(20.0))
                    .flex_none()
                    .items_center()
                    .text_color(cx.theme().muted_foreground)
                    .child(
                        Icon::new(IconName::User)
                            .size(px(16.0))
                            .flex_none()
                            .text_color(cx.theme().primary),
                    )
                    .child(
                        div()
                            .mt(px(3.0))
                            .w(px(1.0))
                            .flex_1()
                            .bg(cx.theme().muted_foreground.opacity(0.46)),
                    ),
            )
            .child(details)
            .into_any_element()
    }

    pub(in crate::app) fn render_agent_delegation_card(
        &mut self,
        row: &TimelineRow,
        delegation: &TimelineDelegationProjection,
        surface_id: &str,
        nesting: u8,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let delegation_id = delegation.delegation_id.as_str().to_string();
        let child_session_id = delegation.child_session_id.clone();
        let expanded = self
            .child_agent_expanded_delegations
            .contains(&delegation_id);
        let title = delegation
            .agent_label
            .clone()
            .filter(|label| !label.trim().is_empty())
            .unwrap_or_else(|| "Child Agent".to_string());
        let agent_identity = self.agent_identity_for_label(&title);
        let card_id = format!("{surface_id}:delegation-card:{}", row.id);
        let toggle_id = format!("{card_id}:toggle");
        let preview_snapshot = if expanded {
            // The preview reads the newest rows of the child's timeline and
            // never its turns, so it asks for rows alone.
            self.child_agent_timeline_snapshot(&child_session_id, ChildAgentSnapshotParts::Rows)
        } else {
            None
        };
        let hidden_count = preview_snapshot
            .as_ref()
            .filter(|snapshot| snapshot.error.is_none())
            .map(|snapshot| {
                snapshot
                    .rows
                    .len()
                    .saturating_sub(CHILD_AGENT_TIMELINE_PREVIEW_ROW_LIMIT)
            })
            .unwrap_or_default();
        let preview = preview_snapshot.map(|snapshot| {
            let preview_surface = format!("{surface_id}:delegation-preview:{delegation_id}");
            self.render_child_agent_timeline_content(
                snapshot,
                &preview_surface,
                true,
                nesting.saturating_add(1),
                cx,
            )
        });
        let toggle_delegation = delegation.clone();
        let title_session_id = child_session_id.clone();
        // When the child is shown in a team split, the card's job is to take the
        // reader to that pane — not to open a second, read-only copy of the same
        // conversation in the right rail. Focus only moves the keyboard; the
        // pane keeps running either way.
        let group_pane = self
            .ui_state
            .sidebar
            .organization
            .group_of_session(child_session_id.as_str())
            .map(str::to_string)
            .filter(|group_id| {
                self.ui_state
                    .sidebar
                    .organization
                    .group(group_id)
                    .is_some_and(|group| group.member_count() > 1)
            });
        let mut header = h_flex()
            .w_full()
            .min_w_0()
            .items_center()
            .gap_1()
            .child(
                Button::new(toggle_id)
                    .ghost()
                    .w_7()
                    .px_0()
                    .icon(if expanded {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    })
                    .tooltip(if expanded {
                        locale::text(
                            "Collapse child timeline",
                            "收起子 Agent 时间线",
                            "收起子 Agent 時間線",
                        )
                    } else {
                        locale::text(
                            "Expand child timeline",
                            "展开子 Agent 时间线",
                            "展開子 Agent 時間線",
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_child_agent_delegation(&toggle_delegation, cx)
                    })),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_sm()
                    .font_medium()
                    .child(title.clone()),
            )
            .child(Self::render_child_agent_status_badge(delegation.status));
        if !delegation.action.trim().is_empty() && delegation.action != title {
            header = header.child(
                div()
                    .min_w_0()
                    .max_w(px(180.0))
                    .truncate()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(delegation.action.clone()),
            );
        }
        let mut details = v_flex().min_w_0().flex_1().gap_2().child(header).child(
            div()
                .w_full()
                .min_w_0()
                .text_xs()
                .line_height(gpui::relative(1.4))
                .text_color(cx.theme().muted_foreground)
                .whitespace_normal()
                .child(delegation.summary.clone()),
        );
        if let Some(preview) = preview {
            details = details.child(div().w_full().min_w_0().pt_1().child(preview));
        }
        if hidden_count > 0 {
            details = details.child(
                div()
                    .w_full()
                    .min_w_0()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(locale::text_filled(
                        "+{count} more...",
                        "还有 {count} 项…",
                        "還有 {count} 項…",
                        &[("count", hidden_count.to_string())],
                    )),
            );
        }
        details = details.child(match group_pane {
            Some(_) => Button::new(format!("{card_id}:locate"))
                .small()
                .ghost()
                .compact()
                .icon(sidebar_icon("icons/vibex/layers.svg"))
                .label(locale::text(
                    "Show in the team",
                    "在团队中查看",
                    "在團隊中查看",
                ))
                .tooltip(locale::text(
                    "Focus this session's pane in the team split",
                    "在团队分屏中定位这个会话的窗格",
                    "在團隊分屏中定位這個會話的窗格",
                ))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let session_id = title_session_id.clone();
                    this.select_session(session_id, cx);
                }))
                .into_any_element(),
            None => Button::new(format!("{card_id}:open"))
                .small()
                .ghost()
                .compact()
                .icon(IconName::ExternalLink)
                .label(locale::text(
                    "Open child Agent task",
                    "打开子 Agent 任务",
                    "開啟子 Agent 任務",
                ))
                .tooltip(locale::text(
                    "Open the full child Agent timeline in the right rail",
                    "在右侧栏打开子 Agent 完整时间线",
                    "在右側欄開啟子 Agent 完整時間線",
                ))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_child_agent_timeline(title_session_id.clone(), cx)
                }))
                .into_any_element(),
        });
        h_flex()
            .id(card_id)
            .w_full()
            .min_w_0()
            .items_stretch()
            .gap_2()
            .py_2()
            .child(
                v_flex()
                    .w(px(20.0))
                    .flex_none()
                    .items_center()
                    .text_color(cx.theme().muted_foreground)
                    .child(
                        div()
                            .size(px(18.0))
                            .flex_none()
                            .child(runtime_agent_icon(&agent_identity)),
                    )
                    .child(
                        div()
                            .mt(px(3.0))
                            .w(px(1.0))
                            .flex_1()
                            .bg(cx.theme().muted_foreground.opacity(0.46)),
                    ),
            )
            .child(details)
            .into_any_element()
    }

    pub(in crate::app) fn render_child_agent_timeline_row(
        &mut self,
        projection: &ChildAgentTimelineRowProjection,
        surface_id: &str,
        compact: bool,
        nesting: u8,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(delegation) = projection.delegation.as_ref()
            && nesting < CHILD_AGENT_TIMELINE_MAX_NESTING
        {
            return self.render_agent_delegation_card(
                &projection.row,
                delegation,
                surface_id,
                nesting,
                cx,
            );
        }
        let row = &projection.row;
        let (icon, tone) = match row.kind {
            TimelineRowKind::UserMessage => (Icon::new(IconName::User), cx.theme().foreground),
            TimelineRowKind::AgentMessage => (Icon::new(IconName::Bot), cx.theme().foreground),
            TimelineRowKind::Error => (Icon::new(IconName::CircleX), cx.theme().danger),
            TimelineRowKind::PermissionRequest | TimelineRowKind::ElicitationRequest => {
                (Icon::new(IconName::Info), cx.theme().warning)
            }
            TimelineRowKind::UiSurface => (Icon::new(IconName::LayoutDashboard), cx.theme().info),
            TimelineRowKind::Collaboration => {
                (Icon::new(IconName::Bot), cx.theme().muted_foreground)
            }
            _ => (Icon::new(IconName::Info), cx.theme().muted_foreground),
        };
        let body = if compact {
            compact_agent_turn_preview_message(&row.body)
        } else {
            row.body.trim().to_string()
        };
        let row_id = format!("{surface_id}:timeline-row:{}", row.id);
        v_flex()
            .id(row_id)
            .w_full()
            .min_w_0()
            .gap_1()
            .rounded(px(5.0))
            .px_2()
            .py(px(6.0))
            .when(row.failed, |this| {
                this.bg(cx
                    .theme()
                    .danger
                    .opacity(if cx.theme().is_dark() { 0.13 } else { 0.08 }))
            })
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .text_color(tone)
                    .child(icon.size(px(14.0)).flex_none())
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .font_medium()
                            .child(row.title.clone()),
                    )
                    .when(row.streaming, |this| this.child(Spinner::new().xsmall()))
                    .when(row.pending_permission, |this| {
                        this.child(
                            div()
                                .flex_none()
                                .rounded(px(4.0))
                                .bg(cx.theme().warning.opacity(0.16))
                                .px_1()
                                .py(px(1.0))
                                .text_xs()
                                .text_color(cx.theme().warning)
                                .child(locale::text("Input required", "需要输入", "需要輸入")),
                        )
                    }),
            )
            .when(!body.is_empty(), |this| {
                this.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .pl_5()
                        .text_xs()
                        .line_height(gpui::relative(1.4))
                        .text_color(cx.theme().muted_foreground)
                        .whitespace_normal()
                        .child(body),
                )
            })
            .into_any_element()
    }

    pub(in crate::app) fn render_child_agent_timeline_content(
        &mut self,
        snapshot: ChildAgentTimelineSnapshot,
        surface_id: &str,
        compact: bool,
        nesting: u8,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if snapshot.rows.is_empty() && snapshot.loading {
            return h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .gap_2()
                .py_2()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(Spinner::new().xsmall())
                .child(locale::text(
                    "Loading timeline",
                    "正在加载时间线",
                    "正在載入時間線",
                ))
                .into_any_element();
        }
        if let Some(error) = snapshot.error {
            return div()
                .w_full()
                .min_w_0()
                .rounded(px(5.0))
                .bg(cx
                    .theme()
                    .danger
                    .opacity(if cx.theme().is_dark() { 0.14 } else { 0.08 }))
                .px_2()
                .py_2()
                .text_xs()
                .text_color(cx.theme().danger)
                .whitespace_normal()
                .child(error)
                .into_any_element();
        }
        if snapshot.rows.is_empty() {
            return div()
                .w_full()
                .min_w_0()
                .py_2()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(if snapshot.loaded {
                    locale::text("No timeline activity", "暂无时间线活动", "暫無時間線活動")
                } else {
                    locale::text(
                        "Waiting for child Agent",
                        "正在等待子 Agent",
                        "正在等待子 Agent",
                    )
                })
                .into_any_element();
        }
        let start = if compact {
            {
                snapshot
                    .rows
                    .len()
                    .saturating_sub(CHILD_AGENT_TIMELINE_PREVIEW_ROW_LIMIT)
            }
        } else {
            Default::default()
        };
        v_flex()
            .w_full()
            .min_w_0()
            .gap(if compact { px(2.0) } else { px(6.0) })
            .children(snapshot.rows.iter().skip(start).map(|row| {
                self.render_child_agent_timeline_row(row, surface_id, compact, nesting, cx)
            }))
            .into_any_element()
    }

    pub(in crate::app) fn render_child_agent_full_timeline(
        &mut self,
        session_id: &VibexSessionId,
        snapshot: ChildAgentTimelineSnapshot,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if snapshot.error.is_some() || snapshot.turns.is_empty() {
            // Nothing to render as a turn, so the rail falls back to the rows
            // it deliberately did not project: a timeline holding only
            // runtime notices has rows and no turn.
            let surface_id = format!("child-agent-panel:{}", session_id.as_str());
            let snapshot = self
                .child_agent_timeline_snapshot(session_id, ChildAgentSnapshotParts::Rows)
                .unwrap_or(snapshot);
            return div()
                .w_full()
                .min_w_0()
                .p_3()
                .child(self.render_child_agent_timeline_content(
                    snapshot,
                    &surface_id,
                    false,
                    0,
                    cx,
                ))
                .into_any_element();
        }
        let turns = snapshot.turns;
        let turn_count = turns.len();
        let revision = snapshot.revision;
        let scroller =
            self.ensure_child_agent_timeline_scroller(session_id, turn_count, revision, cx);
        let weak = cx.weak_entity();
        let row_session_id = session_id.clone();
        let row_turns = turns.clone();
        MessageScroller::new(
            format!("child-agent-timeline:{}", session_id.as_str()),
            scroller,
            move |index, window, cx| {
                let turns = row_turns.clone();
                let session_id = row_session_id.clone();
                weak.update(cx, |this, cx| {
                    let Some(turn) = turns.get(index) else {
                        return div().into_any_element();
                    };
                    let previous = this.child_agent_render_session.replace(session_id);
                    let element = this.render_timeline_turn(
                        turn,
                        index,
                        index == 0,
                        index + 1 == turns.len(),
                        window,
                        cx,
                    );
                    this.child_agent_render_session = previous;
                    element
                })
                .unwrap_or_else(|_| div().into_any_element())
            },
        )
        .size_full()
        .with_list_style(StyleRefinement::default().py_3())
        .with_row_style(StyleRefinement::default().pb_0())
        .into_any_element()
    }

    /// Creates or advances the virtual-list state behind one child Agent tab's
    /// transcript.
    ///
    /// The rail is a live read-only conversation: it opens at the top like the
    /// plain scroll area it replaces, keeps each tab's place, and lets
    /// `MessageScroller` own the virtualization, scrollbar and jump-to-latest
    /// affordance. A growing snapshot appends rows; a shorter one resets and
    /// returns to the row the reader was on. A revision that changed without a
    /// row-count change is a streamed body that needs remeasuring.
    pub(in crate::app) fn ensure_child_agent_timeline_scroller(
        &mut self,
        session_id: &VibexSessionId,
        turn_count: usize,
        revision: u64,
        cx: &mut Context<Self>,
    ) -> Entity<MessageScrollerState> {
        let key = session_id.as_str().to_string();
        let scroller = self
            .child_agent_timeline_scrollers
            .entry(key.clone())
            .or_insert_with(|| {
                cx.new(|cx| {
                    let mut state = MessageScrollerState::new(turn_count, cx);
                    // The rail starts at the top of the conversation, as the
                    // scroll area did before it was virtualized. Moving the
                    // logical top also leaves tail following off, so later
                    // child output does not pull a reader away from history.
                    let _ = state.scroll_to_item(0, cx);
                    state
                })
            })
            .clone();
        let previous_revision = self
            .child_agent_timeline_scroller_revisions
            .insert(key, revision);
        scroller.update(cx, |state, cx| {
            let current = state.item_count();
            if current != turn_count {
                if turn_count > current {
                    let was_empty = current == 0;
                    let _ = state.append(turn_count - current, cx);
                    if was_empty {
                        // The state was created before the first snapshot
                        // landed. `new` follows the tail, so the first append
                        // would otherwise open a live child at its newest row;
                        // the rail has always opened at the top.
                        let _ = state.scroll_to_item(0, cx);
                    }
                } else {
                    let top = state
                        .logical_scroll_top()
                        .item_ix
                        .min(turn_count.saturating_sub(1));
                    state.reset(turn_count, cx);
                    let _ = state.scroll_to_item(top, cx);
                }
            } else if previous_revision.is_some_and(|previous| previous != revision) {
                state.remeasure(cx);
            }
        });
        scroller
    }

    pub(in crate::app) fn render_child_agent_timeline_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tabs = self.child_agent_tabs.clone();
        let active_session_id = self
            .child_agent_active_tab
            .clone()
            .filter(|session_id| tabs.contains(session_id))
            .or_else(|| tabs.last().cloned());
        let active_snapshot = active_session_id.as_ref().and_then(|session_id| {
            self.child_agent_timeline_snapshot(session_id, ChildAgentSnapshotParts::Turns)
        });
        let tab_elements = tabs
            .into_iter()
            .map(|session_id| {
                let active = active_session_id.as_ref() == Some(&session_id);
                let label = self.child_agent_session_label(&session_id);
                let select_session_id = session_id.clone();
                let close_session_id = session_id.clone();
                h_flex()
                    .id(format!("child-agent-tab:{}", session_id.as_str()))
                    .h(px(30.0))
                    .min_w(px(112.0))
                    .max_w(px(220.0))
                    .items_center()
                    .gap_1()
                    .rounded(px(5.0))
                    .border_1()
                    .border_color(if active {
                        cx.theme().accent
                    } else {
                        cx.theme().border
                    })
                    .bg(if active {
                        cx.theme()
                            .accent
                            .opacity(if cx.theme().is_dark() { 0.18 } else { 0.10 })
                    } else {
                        cx.theme().muted.opacity(0.32)
                    })
                    .child(
                        Button::new(format!("select-child-agent-tab:{}", session_id.as_str()))
                            .ghost()
                            .min_w_0()
                            .flex_1()
                            .h_full()
                            .px_2()
                            .justify_start()
                            .label(label)
                            .tooltip(session_id.as_str().to_string())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_child_agent_tab(select_session_id.clone(), cx)
                            })),
                    )
                    .child(
                        Button::new(format!("close-child-agent-tab:{}", session_id.as_str()))
                            .ghost()
                            .w_7()
                            .px_0()
                            .icon(IconName::Close)
                            .tooltip(locale::text(
                                "Close child Agent tab",
                                "关闭子 Agent 标签页",
                                "關閉子 Agent 分頁",
                            ))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.close_child_agent_tab(&close_session_id, cx)
                            })),
                    )
                    .into_any_element()
            })
            .collect::<Vec<_>>();
        let body = if let (Some(session_id), Some(snapshot)) =
            (active_session_id.as_ref(), active_snapshot)
        {
            self.render_child_agent_full_timeline(session_id, snapshot, window, cx)
        } else {
            EmptyState::new()
                .flex_none()
                .items_start()
                .text_left()
                .px_0()
                .py_4()
                .header(EmptyHeader::new().items_start().max_w_full().description(
                    EmptyDescription::new().child(locale::text(
                        "Open a child Agent from the timeline",
                        "从时间线中打开一个子 Agent",
                        "從時間線中開啟一個子 Agent",
                    )),
                ))
                .into_any_element()
        };
        v_flex()
            .id("child-agent-right-rail")
            .size_full()
            .min_w_0()
            .min_h_0()
            // Same rail surface as the files and git panels: the child Agent
            // timeline is another integrated panel of the same strip.
            .bg(theme::semantic_color(
                "right-rail-surface",
                cx.theme().is_dark(),
            ))
            .child(
                h_flex()
                    .w_full()
                    .h(px(42.0))
                    .flex_none()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px_3()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .font_medium()
                            .child(locale::text("Child Agents", "子 Agent", "子 Agent")),
                    )
                    .child(
                        Button::new("close-child-agent-right-rail")
                            .ghost()
                            .w_8()
                            .px_0()
                            .icon(IconName::Close)
                            .tooltip(locale::text("Close panel", "关闭面板", "關閉面板"))
                            .on_click(cx.listener(|this, _, _, cx| this.close_right_rail(cx))),
                    ),
            )
            .when(!tab_elements.is_empty(), |this| {
                this.child(
                    h_flex()
                        .id("child-agent-tabs-scroll")
                        .w_full()
                        .flex_none()
                        .min_w_0()
                        .gap_1()
                        .overflow_x_scroll()
                        .px_2()
                        .py_2()
                        .border_b_1()
                        .border_color(cx.theme().border)
                        .children(tab_elements),
                )
            })
            .child(
                div()
                    .id("child-agent-timeline-scroll")
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .child(body),
            )
            .into_any_element()
    }

    pub(in crate::app) fn render_timeline_row(
        &mut self,
        row: &TimelineRow,
        turn: &TimelineConversationTurn,
        content_before_actions: Option<AnyElement>,
        answer_metadata: Option<AnyElement>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let conversation_conclusion = turn
            .conclusion_row
            .as_ref()
            .is_some_and(|conclusion| conclusion.id == row.id);
        let turn_live = self.activity_turn_is_live(turn);
        if let Some(delegation) = timeline_row_delegation(row, &self.active_timeline().items) {
            let surface_id = if self.rendering_child_agent_timeline() {
                "child-agent-full"
            } else {
                "main"
            };
            return self.render_agent_delegation_card(row, &delegation, surface_id, 0, cx);
        }
        // Keep prose in the document flow and lightweight activity on compact
        // lines. Structured commands use cards only when the session preference
        // enables their enhanced display.
        let mut content_before_actions = content_before_actions;
        let mut answer_metadata = answer_metadata;
        let element = match row.kind {
            TimelineRowKind::UserMessage => {
                self.render_user_message_row(row, None, UserMessageTurnState::default(), window, cx)
            }
            TimelineRowKind::AgentMessage => self.render_agent_message_row(
                row,
                conversation_conclusion,
                content_before_actions.take(),
                answer_metadata.take(),
                cx,
            ),
            TimelineRowKind::Reasoning => self.render_thought_process_row(row, window, cx),
            TimelineRowKind::Plan | TimelineRowKind::TodoUpdate => {
                self.render_plan_activity(row, turn_live, window, cx)
            }
            TimelineRowKind::Error => self.render_error_row(row, conversation_conclusion, cx),
            TimelineRowKind::PermissionRequest if self.rendering_child_agent_timeline() => {
                self.render_fallback_process_row(row, cx)
            }
            TimelineRowKind::PermissionRequest => self.render_permission_request_card(row, cx),
            TimelineRowKind::ElicitationRequest => {
                if self.rendering_child_agent_timeline() {
                    self.render_fallback_process_row(row, cx)
                } else {
                    self.render_elicitation_request_card(row, window, cx)
                }
            }
            TimelineRowKind::UiSurface => {
                if self.rendering_child_agent_timeline() {
                    self.render_fallback_process_row(row, cx)
                } else {
                    self.render_ui_surface_card(row, window, cx)
                }
            }
            TimelineRowKind::Command
                if !self.rendering_child_agent_timeline()
                    && self.ui_state.session.enhanced_command_execution_display =>
            {
                self.render_command_execution_card(row, None, turn_live, window, cx)
            }
            TimelineRowKind::Command => {
                self.render_process_activity_line(row, turn_live, window, cx)
            }
            TimelineRowKind::FileOperation
                if !self.rendering_child_agent_timeline()
                    && self.ui_state.session.enhanced_file_operation_display =>
            {
                self.render_file_operation_card(row, turn_live, window, cx)
            }
            TimelineRowKind::FileOperation => {
                self.render_process_activity_line(row, turn_live, window, cx)
            }
            TimelineRowKind::ImageGeneration => {
                self.render_image_generation_card(row, turn_live, window, cx)
            }
            TimelineRowKind::ToolCall if row.subagent_ref.is_some() => {
                self.render_claude_subagent_card(row, turn, window, cx)
            }
            TimelineRowKind::ToolCall
            | TimelineRowKind::WebSearch
            | TimelineRowKind::Collaboration
            | TimelineRowKind::Retry => {
                self.render_process_activity_line(row, turn_live, window, cx)
            }
            TimelineRowKind::GitNotice
            | TimelineRowKind::SystemNotice
            | TimelineRowKind::PermissionResolution
            | TimelineRowKind::ElicitationResolution
            | TimelineRowKind::UiSurfaceAction => self.render_fallback_process_row(row, cx),
        };
        let element = if let Some(content) = content_before_actions {
            v_flex()
                .w_full()
                .min_w_0()
                .gap_3()
                .child(element)
                .child(content)
                .into_any_element()
        } else {
            element
        };
        // Process rows in the child Agent rail belong to a transcript that is
        // not the borrowed view, so the activity menu could not read the row it
        // was opened on. The rail stays read-only for process lines.
        let element = if self.rendering_child_agent_timeline()
            || matches!(
                row.kind,
                TimelineRowKind::UserMessage
                    | TimelineRowKind::AgentMessage
                    | TimelineRowKind::UiSurface
            ) {
            element
        } else {
            let menu_entity = cx.weak_entity();
            let menu_row_id = row.id.clone();
            let menu_session_id = self.timeline.session_id.clone();
            let menu_row_is_live_view =
                self.timeline.session_id.as_ref() == self.view_session_id.as_ref();
            div()
                .id(format!("timeline-row-context:{}", row.id))
                .w_full()
                .min_w_0()
                .context_menu(move |menu, window, cx| {
                    let Some(entity) = menu_entity.upgrade() else {
                        return menu;
                    };
                    let row_id = menu_row_id.clone();
                    let session_id = menu_session_id.clone();
                    entity.update(cx, |this, cx| {
                        this.with_session_view_for_render(session_id.as_ref(), |this| {
                            this.build_activity_context_menu(
                                menu,
                                window,
                                cx,
                                menu_entity.clone(),
                                row_id,
                                session_id.clone(),
                                menu_row_is_live_view,
                            )
                        })
                    })
                })
                .child(element)
                .into_any_element()
        };
        self.highlight_session_search_rows(std::slice::from_ref(row), element, cx)
    }

    /// Wraps one row's element so the row the find bar is on — or the card the
    /// permission alert points at — can be scrolled into view once it has been
    /// laid out.
    ///
    /// The wrapper paints nothing: a find match is tinted inside the row's own
    /// text — see [`Self::session_search_highlighted_row_text`] — and the alert
    /// only needs its card on screen. It exists for one row, and only until
    /// that row has been revealed.
    pub(in crate::app) fn highlight_session_search_rows(
        &self,
        rows: &[TimelineRow],
        element: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let aim = if self.permission_reveal_pending_for_rows(rows) {
            AGENT_PERMISSION_REVEAL_AIM
        } else {
            let Some(highlight) = self.session_search_highlight_for_rows(rows) else {
                return element;
            };
            if !highlight.active || !self.session_search_reveal_pending_for_rows(rows) {
                return element;
            }
            highlight.aim
        };
        // The find bar searches the open conversation, and the child-agent
        // panel scrolls its own handle, so a reveal must never nudge it.
        if self.rendering_child_agent_timeline() {
            return element;
        }
        let item_ids = rows
            .iter()
            .flat_map(|row| row.item_ids.iter().cloned())
            .collect::<Vec<_>>();
        let entity = cx.weak_entity();
        div()
            .w_full()
            .min_w_0()
            .on_prepaint(move |bounds, _, cx| {
                let _ = entity.update(cx, |this, cx| {
                    // The shift itself cannot be applied here: `ListState`
                    // borrows its own layout for the whole prepaint, and
                    // reading or writing the offset inside that borrow panics.
                    // The row reports where it landed; the next render moves
                    // the viewport onto it.
                    this.reveal_session_search_row(&item_ids, aim, bounds, cx);
                });
            })
            .child(element)
            .into_any_element()
    }

    pub(in crate::app) fn session_search_reveal_pending_for_rows(
        &self,
        rows: &[TimelineRow],
    ) -> bool {
        self.pending_session_search_reveal_item_id
            .as_ref()
            .is_some_and(|pending| {
                rows.iter()
                    .any(|row| row.item_ids.iter().any(|item_id| item_id == pending))
            })
    }

    pub(in crate::app) fn permission_reveal_pending_for_rows(&self, rows: &[TimelineRow]) -> bool {
        self.pending_permission_reveal_item_id
            .as_ref()
            .is_some_and(|pending| {
                rows.iter()
                    .any(|row| row.item_ids.iter().any(|item_id| item_id == pending))
            })
    }

    /// Nudges the timeline so a laid-out match row — or the keyword inside a
    /// row taller than the viewport — sits inside the visible area.
    ///
    /// The virtual list can only scroll to whole turns, and one turn is
    /// routinely taller than the viewport: an expanded process section alone
    /// can be. The row therefore reports its own painted bounds once it has
    /// been laid out, and the offset moves by the smallest amount that brings
    /// the match — or the permission alert's card — into view.
    pub(in crate::app) fn reveal_session_search_row(
        &mut self,
        item_ids: &[String],
        aim: f32,
        bounds: Bounds<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let reveals_permission = self
            .pending_permission_reveal_item_id
            .as_ref()
            .is_some_and(|pending| item_ids.iter().any(|item_id| item_id == pending));
        let reveals_match = self
            .pending_session_search_reveal_item_id
            .as_ref()
            .is_some_and(|pending| item_ids.iter().any(|item_id| item_id == pending));
        if !reveals_permission && !reveals_match {
            return;
        }
        if reveals_permission {
            self.pending_permission_reveal_item_id = None;
        }
        if reveals_match {
            self.pending_session_search_reveal_item_id = None;
        }
        // The row's prepaint bounds already carry the scroll offset, so they
        // are directly comparable with the viewport. A viewport with no height
        // has nothing to reveal inside, and the turn-level scroll the caller
        // already asked for still stands.
        //
        // The viewport is the one recorded before the element was built, not a
        // read of the list now: this runs inside the list's own prepaint, and
        // `viewport_bounds` borrows the layout that prepaint already holds.
        let viewport = self.timeline_viewport;
        if viewport.size.height <= px(0.0) {
            return;
        }
        let delta_y = session_search_reveal_delta(bounds, viewport, aim);
        if delta_y == px(0.0) {
            return;
        }
        // The shift cannot be applied here. Every way to move a `ListState`
        // reads its current position first — `scroll_by` calls
        // `logical_scroll_top`, `viewport_bounds` borrows the layout — and this
        // runs inside the list's own prepaint, which already holds that borrow.
        // Park the distance and let the next render apply it.
        self.pending_timeline_reveal_delta += delta_y;
        cx.notify();
    }

    /// What a row's text should highlight, whether it holds the match the find
    /// bar is currently on, and where inside the row that match sits.
    ///
    /// `None` means the row carries no match, or carries no searchable text at
    /// all: tool activity is not part of the search index, so it must not be
    /// highlighted just because the query happens to appear in it.
    pub(in crate::app) fn session_search_highlight_for_rows(
        &self,
        rows: &[TimelineRow],
    ) -> Option<SessionSearchHighlight> {
        // The bar searches the focused pane's conversation, so only that pane
        // highlights: a split would otherwise tint every pane's copy of the
        // query while the count and the active match describe one of them.
        if self.conversation_find_open
            && !self.conversation_find_query.is_empty()
            && self.timeline.session_id.as_ref() == self.selected_session_id.as_ref()
        {
            let query = self.conversation_find_query.as_str();
            let matched_text = rows.iter().find_map(|row| {
                if !timeline_row_is_search_text(row.kind) {
                    return None;
                }
                let text = session_search_row_text(row);
                (!session_search_match_ranges(&text, query).is_empty()).then_some(text)
            })?;
            let active = self
                .conversation_find_active_item_id
                .as_ref()
                .is_some_and(|active_id| {
                    rows.iter()
                        .any(|row| row.item_ids.iter().any(|id| id == active_id))
                });
            let ordinal = if active {
                self.conversation_find_active_match_ordinal
            } else {
                0
            };
            return Some(SessionSearchHighlight {
                query: Arc::from(query),
                active,
                aim: session_search_match_aim(&matched_text, query, ordinal),
            });
        }
        let query = self.session_search_highlight_query.as_deref()?;
        let item_id = self.session_search_highlight_item_id.as_deref()?;
        let matched_text = rows.iter().find_map(|row| {
            if !timeline_row_is_search_text(row.kind)
                || !row.item_ids.iter().any(|candidate| candidate == item_id)
            {
                return None;
            }
            Some(session_search_row_text(row))
        })?;
        Some(SessionSearchHighlight {
            query: Arc::from(query),
            active: true,
            aim: session_search_match_aim(&matched_text, query, 0),
        })
    }

    pub(in crate::app) fn session_search_highlighted_row_text(
        &self,
        row: &TimelineRow,
        text: String,
        cx: &App,
    ) -> StyledText {
        let Some(highlight) = self.session_search_highlight_for_rows(std::slice::from_ref(row))
        else {
            return StyledText::new(text);
        };
        session_search_highlighted_text(
            text,
            &highlight.query,
            session_search_keyword_highlight(highlight.active, cx),
        )
    }

    /// One row's activity projection, memoized per row revision and locale.
    ///
    /// The activity is the summary line of a row: its action, target and path.
    /// A group header summarizes every member row before it paints, and the
    /// rows inside an expanded group project on their own way to their cards,
    /// so both reuse here rather than rebuilding the same strings each frame.
    pub(in crate::app) fn activity_projection_cached(
        &mut self,
        row: &TimelineRow,
    ) -> Rc<timeline_activity::Activity> {
        let locale = locale::current_locale();
        if let Some((sequence, cached)) = self.timeline_activity_projections.get(&row.id)
            && *sequence == row.last_sequence
            && cached.locale == locale
        {
            return cached.activity.clone();
        }
        let activity = {
            let payload = self.timeline_row_latest_item(row).map(|item| &item.payload);
            Rc::new(timeline_activity::project(row, payload))
        };
        insert_bounded_timeline_projection(
            &mut self.timeline_activity_projections,
            row.id.clone(),
            row.last_sequence,
            CachedActivityProjection {
                locale,
                activity: activity.clone(),
            },
            TIMELINE_ACTIVITY_PROJECTION_CACHE_LIMIT,
            TIMELINE_ACTIVITY_PROJECTION_CACHE_BYTES,
            CachedActivityProjection::approximate_bytes,
        );
        activity
    }

    /// Tool/command card projection, memoized per row revision and locale.
    ///
    /// Building one clones the payload strings (command output, tool summaries),
    /// and an expanded turn renders hundreds of these rows on every frame.
    pub(in crate::app) fn tool_card_projection_cached(
        &mut self,
        row: &TimelineRow,
    ) -> Rc<ToolCardProjection> {
        if let Some((sequence, projection)) = self.timeline_tool_card_projections.get(&row.id)
            && *sequence == row.last_sequence
            && projection.locale == locale::current_locale()
        {
            return projection.clone();
        }
        let projection = {
            let item = self.timeline_row_latest_item(row);
            let mut projection = tool_card_projection(row, item.map(|item| &item.payload));
            projection.details_pending = item.is_some_and(|item| !item.has_complete_payload());
            Rc::new(projection)
        };
        insert_bounded_timeline_projection(
            &mut self.timeline_tool_card_projections,
            row.id.clone(),
            row.last_sequence,
            projection.clone(),
            TIMELINE_TOOL_PROJECTION_CACHE_LIMIT,
            TIMELINE_TOOL_PROJECTION_CACHE_BYTES,
            |projection| projection.approximate_bytes(),
        );
        projection
    }

    pub(in crate::app) fn agent_turn_file_changes_cached(
        &mut self,
        turn: &TimelineConversationTurn,
    ) -> Rc<TurnFileChangesSummary> {
        // Reasoning chunks advance the turn's end sequence but cannot change
        // its file summary. Key this cache by the latest file-operation row so
        // thought streaming reuses the existing diff projection.
        let sequence = timeline_turn_file_changes_cache_sequence(turn);
        if let Some((cached_sequence, summary)) = self.timeline_turn_file_changes.get(&turn.id)
            && *cached_sequence == sequence
        {
            return summary.clone();
        }
        // The summary belongs to the view being rendered, so the workspace root
        // it resolves paths against is that view's session — the selected one
        // for the primary workbench, the pane's own while a split renders it.
        let workspace_root = self
            .view_session()
            .map(|session| session.workspace_root.clone());
        let summary = {
            let timeline = self.active_timeline();
            Rc::new(agent_turn_file_changes(
                turn,
                &timeline.items,
                workspace_root.as_deref(),
            ))
        };
        insert_bounded_timeline_projection(
            &mut self.timeline_turn_file_changes,
            turn.id.clone(),
            sequence,
            summary.clone(),
            TIMELINE_TURN_FILE_CHANGES_CACHE_LIMIT,
            TIMELINE_TURN_FILE_CHANGES_CACHE_BYTES,
            |summary| summary.approximate_bytes(),
        );
        summary
    }

    /// File snapshots can be large, and a line diff is substantially more expensive than
    /// rendering its bounded preview. Reuse the projection until the timeline row changes,
    /// borrowing the row's latest [`vibex_core::FileOperationPayload`] without cloning its
    /// full snapshot strings on every frame.
    pub(in crate::app) fn agent_file_diff_preview_cached_for_row(
        &mut self,
        row: &TimelineRow,
        fallback_operation: Option<&vibex_core::FileOperationPayload>,
    ) -> Option<(String, Option<Rc<AgentFileDiffPreview>>)> {
        let cached_preview = self
            .timeline_file_diff_previews
            .get(&row.id)
            .filter(|(sequence, _)| *sequence == row.last_sequence)
            .map(|(_, preview)| preview.clone());
        let (path, computed_preview) = {
            let operation = self
                .timeline_row_latest_item(row)
                .and_then(|item| match &item.payload {
                    TimelinePayload::FileOperation(operation) => Some(operation),
                    _ => None,
                })
                .or(fallback_operation)?;
            let path = operation.path.clone();
            if cached_preview.is_some() {
                return Some((path, cached_preview));
            }
            let preview = file_operation_has_diff(operation)
                .then(|| Rc::new(agent_file_operation_diff_preview(operation)));
            (path, preview)
        };
        if let Some(preview) = computed_preview.as_ref() {
            insert_bounded_timeline_projection(
                &mut self.timeline_file_diff_previews,
                row.id.clone(),
                row.last_sequence,
                preview.clone(),
                TIMELINE_FILE_DIFF_PREVIEW_CACHE_LIMIT,
                TIMELINE_FILE_DIFF_PREVIEW_CACHE_BYTES,
                |preview| preview.approximate_bytes(),
            );
        }
        Some((path, computed_preview))
    }

    pub(in crate::app) fn agent_file_diff_scroll_handle(
        &mut self,
        row_id: &str,
    ) -> gpui::ScrollHandle {
        if let Some(scroll) = self.timeline_file_diff_scrolls.get(row_id) {
            return scroll.clone();
        }
        if self.timeline_file_diff_scrolls.len() >= TIMELINE_FILE_DIFF_SCROLL_CACHE_LIMIT
            && let Some(evicted) = self.timeline_file_diff_scrolls.keys().next().cloned()
        {
            self.timeline_file_diff_scrolls.remove(&evicted);
        }
        let scroll = gpui::ScrollHandle::new();
        self.timeline_file_diff_scrolls
            .insert(row_id.to_string(), scroll.clone());
        scroll
    }

    /// Whether a body is read through a viewport of its own.
    ///
    /// The body's length is the whole question. A folded body draws its head,
    /// and the head is as long as the fold allowance; once that allowance passed
    /// the viewport minimum, every folded report would put a body-sized surface
    /// back on the frame path. Splitting by length instead makes the allowance a
    /// reading choice: what a fold hides costs a frame nothing, and what it
    /// shows costs only the chunks the screen reaches.
    pub(in crate::app) fn timeline_body_windowed(&self, text: &str) -> bool {
        text.len() > TIMELINE_BODY_VIEWPORT_MIN_BYTES
    }

    /// The height a row's prose takes: a body's own estimate, or what the chunk
    /// table a windowed one is read through says its chunks add up to.
    ///
    /// A windowed body answers from its table, which the frame already holds:
    /// measuring it by scanning the prose instead would put the body's own
    /// length back into every frame, which is the cost the window exists to take
    /// out. The row is as tall as the body either way — the reader scrolls the
    /// screen through it, so nothing hides behind a second viewport.
    pub(in crate::app) fn timeline_body_drawn_height(
        &self,
        row: &TimelineRow,
        visible_body: &str,
        chars_per_line: usize,
        windowed: bool,
    ) -> f32 {
        if !windowed {
            return estimated_markdown_body_height(visible_body, chars_per_line);
        }
        self.timeline_body
            .windows
            .get(row.id.as_str())
            .filter(|(revision, window)| {
                *revision == row.last_sequence && window.body_len == visible_body.len()
            })
            .map(|(_, window)| f32::from(window.total_height()))
            .unwrap_or_else(|| estimated_markdown_body_height(visible_body, chars_per_line))
    }

    /// The chunk table a windowed body lays out, cut on the row's revision.
    ///
    /// The table is the body's own ranges and one height per chunk, so it
    /// survives every frame the body is on screen: the split runs once per
    /// revision, and each chunk's height is estimated until the window has
    /// shown it.
    pub(in crate::app) fn timeline_body_window(
        &mut self,
        row_id: &str,
        revision: i64,
        body: &str,
        chars_per_line: usize,
    ) -> Rc<TimelineBodyWindow> {
        if let Some((cached_revision, window)) = self.timeline_body.windows.get(row_id)
            && *cached_revision == revision
            && window.body_len == body.len()
        {
            return window.clone();
        }
        let chunks = timeline_body_chunks(body);
        let heights = chunks
            .iter()
            .map(|range| {
                estimated_markdown_body_height(
                    body.get(range.clone()).unwrap_or_default(),
                    chars_per_line,
                )
            })
            .collect();
        let window = Rc::new(TimelineBodyWindow {
            revision,
            body_len: body.len(),
            chunks,
            heights,
        });
        insert_bounded_timeline_projection(
            &mut self.timeline_body.windows,
            row_id.to_string(),
            revision,
            window.clone(),
            TIMELINE_BODY_WINDOW_CACHE_LIMIT,
            TIMELINE_BODY_WINDOW_CACHE_BYTES,
            |window| {
                window.chunks.len()
                    * (std::mem::size_of::<Range<usize>>() + std::mem::size_of::<f32>())
            },
        );
        window
    }

    /// Record the heights a windowed body's window measured.
    ///
    /// The box's own extent follows them, so the reader scrolling on gets the
    /// real page rather than the estimate the table started with.
    pub(in crate::app) fn record_timeline_body_heights(
        &mut self,
        row_id: &str,
        revision: i64,
        measurements: &[(usize, f32)],
    ) {
        let Some((cached_revision, window)) = self.timeline_body.windows.get_mut(row_id) else {
            return;
        };
        if *cached_revision != revision {
            return;
        }
        let window = Rc::make_mut(window);
        for (index, height) in measurements {
            let Some(slot) = window.heights.get_mut(*index) else {
                continue;
            };
            if (*slot - *height).abs() > 0.5 {
                *slot = *height;
            }
        }
    }

    /// A body read through its own viewport.
    ///
    /// The chunks travel through the same windowed body the process groups use:
    /// it reserves the table's height and builds only the chunks the box shows,
    /// so an opened megabyte lays out a screenful. Each chunk is a Markdown
    /// surface of its own, which is what buys the bound — selection therefore
    /// lives inside a chunk, and the row's copy control stays the way to take
    /// the whole body.
    pub(in crate::app) fn render_windowed_body(
        &mut self,
        row: &TimelineRow,
        body: Arc<str>,
        search: Option<SessionSearchHighlight>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let chars_per_line = self.estimated_timeline_chars_per_line();
        let window = self.timeline_body_window(&row.id, row.last_sequence, &body, chars_per_line);
        let origins = Rc::new(window.origins());
        let total_height = window.total_height();
        let row_id = row.id.clone();
        let revision = row.last_sequence;
        let presentation = if row.kind == TimelineRowKind::Reasoning {
            MarkdownPresentation::Thought
        } else {
            MarkdownPresentation::Agent
        };
        let entity = cx.weak_entity();
        let window_session_id = if self.rendering_child_agent_timeline() {
            None
        } else {
            self.timeline.session_id.clone()
        };
        let build_entity = entity.clone();
        let build_session_id = window_session_id.clone();
        let build_row_id = row_id.clone();
        let build_body = body.clone();
        let build_search = search.clone();
        let build_row = Box::new(move |index: usize, _window: &mut Window, cx: &mut App| {
            build_entity
                .update(cx, |this, cx| {
                    this.with_session_view_for_render(build_session_id.as_ref(), |this| {
                        let Some((cached_revision, window)) =
                            this.timeline_body.windows.get(&build_row_id)
                        else {
                            return Empty.into_any_element();
                        };
                        if *cached_revision != revision || window.body_len != build_body.len() {
                            return Empty.into_any_element();
                        }
                        let source = window.source(&build_body, index);
                        let source = this.annotate_session_markdown_source(
                            &format!("markdown-chunk:{build_row_id}:{index}"),
                            source,
                            revision,
                            false,
                        );
                        let state = this.markdown_text_state(
                            &format!("markdown-chunk:{build_row_id}:{index}"),
                            &source,
                            build_search.as_ref(),
                            false,
                            cx,
                        );
                        let image_plugin = this.session_image_plugin(build_entity.clone());
                        let token_plugin = this.inline_token_markdown_plugin(
                            build_entity.clone(),
                            Arc::new(BTreeMap::new()),
                            None,
                            cx,
                        );
                        let reply_card_plugin = (presentation == MarkdownPresentation::Agent)
                            .then(|| this.reply_card_markdown_plugin(build_entity.clone(), false));
                        let link_entity = build_entity.clone();
                        session_markdown_text_view(
                            &state,
                            presentation,
                            cx,
                            image_plugin,
                            Some(token_plugin),
                            reply_card_plugin,
                            move |url, _, window, cx| {
                                let _ = link_entity.update(cx, |this, cx| {
                                    this.open_markdown_link(url, "", window, cx)
                                });
                            },
                        )
                        .w_full()
                        .min_w_0()
                        .into_any_element()
                    })
                })
                .unwrap_or_else(|_| Empty.into_any_element())
        });
        let record_entity = entity;
        let record_session_id = window_session_id;
        let record_row_id = row_id.clone();
        let record = Box::new(move |measurements: &[(usize, f32)], cx: &mut App| {
            let Some(entity) = record_entity.upgrade() else {
                return;
            };
            let already_settled = {
                let this = entity.read(cx);
                let view = match record_session_id.as_ref() {
                    Some(sid) if this.timeline.session_id.as_ref() != Some(sid) => {
                        this.session_views.get(sid.as_str())
                    }
                    _ => Some(&this.view),
                };
                let Some((cached_revision, window)) =
                    view.and_then(|view| view.timeline_body.windows.get(&record_row_id))
                else {
                    return;
                };
                if *cached_revision != revision {
                    return;
                }
                measurements.iter().all(|&(index, height)| {
                    window
                        .heights
                        .get(index)
                        .is_none_or(|&slot| (slot - height).abs() <= 0.5)
                })
            };
            if already_settled {
                return;
            }
            entity.update(cx, |this, _| {
                this.with_session_view_for_render(record_session_id.as_ref(), |this| {
                    this.record_timeline_body_heights(&record_row_id, revision, measurements);
                });
            });
        });
        let selector = format!("timeline-body-window:{}", row.id);
        let debug_selector = selector.clone();
        // The body sits in the transcript and scrolls with it: the screen is the
        // window. The element reserves the room the chunks add up to and lays
        // out only the ones the screen shows, so there is no second scroll and
        // no second pair of edges cutting the prose in the middle of the page.
        div()
            .id(selector)
            .debug_selector(move || debug_selector.clone())
            .w_full()
            .min_w_0()
            .child(timeline_group_body::timeline_group_body(
                origins,
                total_height,
                px(TIMELINE_BODY_CHUNK_OVERSCAN_PX),
                self.timeline_rows_hang_from_bottom(),
                build_row,
                record,
            ))
            .into_any_element()
    }

    /// Copy a row's whole body, folded or windowed.
    ///
    /// The surface draws what the row's shape allows; the clipboard reads the
    /// row, so what the reader copies is what the row says.
    pub(in crate::app) fn copy_timeline_row_body(&self, row_id: &str, cx: &mut Context<Self>) {
        let body = self
            .conversation_turns_cache
            .iter()
            .flat_map(|turn| turn.rows())
            .find(|row| row.id == row_id)
            .map(|row| row.body.clone());
        if let Some(body) = body {
            cx.write_to_clipboard(ClipboardItem::new_string(body));
        }
    }

    /// The row with `row_id` in the conversation this view is drawing,
    /// including a row drawn inside a subagent card.
    pub(in crate::app) fn timeline_row_by_id(&self, row_id: &str) -> Option<&TimelineRow> {
        self.conversation_turns_cache
            .iter()
            .find_map(|turn| turn.rows().find(|row| row.id == row_id))
    }

    /// Copy the conversation as prose: user messages and Agent answers only.
    ///
    /// Process rows are deliberately left out. A reader asking for the
    /// conversation wants a transcript they can paste into an issue or a
    /// document, not every command the Agent ran on the way there.
    pub(in crate::app) fn copy_conversation(&mut self, cx: &mut Context<Self>) {
        let title = self
            .view_session()
            .map(|session| self.display_session_title(session).trim().to_string())
            .filter(|title| !title.is_empty());
        let turns = self.conversation_turns_cached();
        let mut out = String::new();
        if let Some(title) = title {
            out.push_str("# ");
            out.push_str(&title);
            out.push_str("\n\n");
        }
        for turn in turns.iter() {
            if let Some(row) = turn.user_row.as_ref() {
                push_conversation_row(&mut out, "You", &row.body);
            }
            if let Some(row) = turn.conclusion_row.as_ref() {
                push_conversation_row(&mut out, "Agent", &row.body);
            }
        }
        if !out.trim().is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(out.trim_end().to_string()));
        }
    }

    /// Copy one turn's user message and final answer.
    pub(in crate::app) fn copy_turn(&mut self, turn_id: &str, cx: &mut Context<Self>) {
        let turns = self.conversation_turns_cached();
        let Some(turn) = turns.iter().find(|turn| turn.id == turn_id) else {
            return;
        };
        let mut out = String::new();
        if let Some(row) = turn.user_row.as_ref() {
            push_conversation_row(&mut out, "You", &row.body);
        }
        if let Some(row) = turn.conclusion_row.as_ref() {
            push_conversation_row(&mut out, "Agent", &row.body);
        }
        if !out.trim().is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(out.trim_end().to_string()));
        }
    }

    /// Insert `text` as a Markdown blockquote at the composer caret.
    ///
    /// The quote is inserted rather than replacing the draft: a reader can
    /// select a paragraph, quote it, and keep writing around it. The composer
    /// keeps the keyboard afterwards so the follow-up can be typed straight
    /// away.
    pub(in crate::app) fn quote_in_composer(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let quoted = context_menu_blockquote(text);
        if quoted.is_empty() {
            return;
        }
        let input = self.ensure_composer_input(window, cx);
        let existing = input.read(cx).value().to_string();
        let prefix = if existing.trim().is_empty() || existing.ends_with("\n\n") {
            ""
        } else if existing.ends_with('\n') {
            "\n"
        } else {
            "\n\n"
        };
        let insertion = format!("{prefix}{quoted}\n\n");
        input.update(cx, |input, cx| {
            input.insert(insertion, window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    /// Open the conversation find bar, optionally seeded with a query.
    pub(in crate::app) fn open_conversation_find_with_query(
        &mut self,
        query: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.conversation_context_active() {
            return;
        }
        self.conversation_find_open = true;
        self.conversation_find.update(cx, |input, cx| {
            if let Some(query) = query.as_ref().filter(|query| !query.trim().is_empty()) {
                input.set_value(query.clone(), window, cx);
            }
            input.focus(window, cx);
        });
        self.reveal_active_conversation_find_match(cx);
        cx.notify();
    }

    /// The Markdown source behind a selection that stays inside one surface.
    ///
    /// A selection spanning rows has no single source range, so it copies as
    /// plain text. User messages are escaped for rendering, so their source is
    /// not useful as Markdown and they are deliberately excluded by the caller.
    pub(in crate::app) fn selected_markdown_source(
        &self,
        child_session: Option<&str>,
        prefixes: &[String],
        window_text: &str,
        cx: &App,
    ) -> Option<String> {
        let table = match child_session {
            Some(session_id) => self.child_agent_markdown_states.get(session_id)?,
            None => &self.markdown_text_states,
        };
        let mut matches = 0;
        let mut source = None;
        for (id, entry) in table {
            if !markdown_surface_matches(id, prefixes) {
                continue;
            }
            let (selected, range) = {
                let state = entry.state.read(cx);
                (state.selected_text(), state.selected_source_range())
            };
            if selected.is_empty() {
                continue;
            }
            matches += 1;
            if selected.trim() != window_text.trim() {
                continue;
            }
            if let Some(range) = range
                && let Some(text) = entry.source.get(crate::markdown::map_prepared_source_range(
                    &entry.prepared_edits,
                    range,
                ))
            {
                source = Some(text.to_string());
            }
        }
        (matches == 1).then_some(source).flatten()
    }

    /// Whether the right-clicked row participates in the current selection.
    pub(in crate::app) fn row_has_markdown_selection(
        &self,
        child_session: Option<&str>,
        prefixes: &[String],
        cx: &App,
    ) -> bool {
        let table = match child_session {
            Some(session_id) => self.child_agent_markdown_states.get(session_id),
            None => Some(&self.markdown_text_states),
        };
        table.is_some_and(|table| {
            table.iter().any(|(id, entry)| {
                markdown_surface_matches(id, prefixes)
                    && !entry.state.read(cx).selected_text().is_empty()
            })
        })
    }

    /// Returns the regular Markdown link destination under `point` for a row, if any.
    pub(in crate::app) fn markdown_link_at_point_for_row(
        &self,
        point: Point<Pixels>,
        child_session: Option<&str>,
        prefixes: &[String],
        cx: &App,
    ) -> Option<String> {
        let table = match child_session {
            Some(session_id) => self.child_agent_markdown_states.get(session_id),
            None => Some(&self.markdown_text_states),
        }?;
        for (id, entry) in table {
            if !markdown_surface_matches(id, prefixes) {
                continue;
            }
            let state = entry.state.read(cx);
            let Some(hit) = state.source_offset_for_point(point) else {
                continue;
            };
            // Inline tokens and embedded images render their own context menus.
            if hit.atom().is_some() {
                continue;
            }
            let offset = hit.offset();
            let Some(span) = crate::markdown::link_spans(&entry.prepared_source)
                .into_iter()
                .find(|span| {
                    span.visible_range.start <= offset && offset <= span.visible_range.end
                })
            else {
                continue;
            };
            // Reject clicks in blank whitespace outside the hit glyph's line or
            // beyond the link's leading/trailing edge.
            if let Some(caret) = state.bounds_for_source_offset(offset, hit.affinity()) {
                let tolerance = px(2.0);
                if point.y < caret.top() - tolerance || point.y > caret.bottom() + tolerance {
                    continue;
                }
                if offset == span.visible_range.start && point.x < caret.left() - tolerance {
                    continue;
                }
                if offset == span.visible_range.end && point.x > caret.right() + tolerance {
                    continue;
                }
            }
            if span
                .url
                .starts_with(vibex_ui::inline_token::INLINE_TOKEN_URL_PREFIX)
                || span.url.starts_with("vibex-attachment:")
            {
                continue;
            }
            return Some(span.url);
        }
        None
    }

    /// The shared readable detail projection behind an activity row.
    pub(in crate::app) fn activity_details(
        &self,
        row: &TimelineRow,
    ) -> Vec<vibex_ui::tool_detail::Detail> {
        let payload = self.timeline_row_latest_item(row).map(|item| &item.payload);
        let workspace_root = self
            .view_session()
            .map(|session| session.workspace_root.as_str());
        vibex_ui::tool_detail::project(
            row,
            payload,
            workspace_root,
            locale::current_locale().shared(),
        )
    }

    /// Copy the text an activity row is asking about.
    pub(in crate::app) fn copy_activity_text(
        &mut self,
        row_id: &str,
        mode: ActivityCopyMode,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.timeline_row_by_id(row_id).cloned() else {
            return;
        };
        let payload = self
            .timeline_row_latest_item(&row)
            .map(|item| item.payload.clone());
        let details = self.activity_details(&row);
        let text = match mode {
            ActivityCopyMode::Primary => match payload.as_ref() {
                Some(TimelinePayload::Command(command)) => command.command.clone(),
                Some(TimelinePayload::FileOperation(operation)) => operation.path.clone(),
                Some(TimelinePayload::UiSurface(surface)) => {
                    ui_surface_card::ui_surface_copy_markdown(surface)
                }
                _ => row.body.clone(),
            },
            ActivityCopyMode::Path => match payload.as_ref() {
                Some(TimelinePayload::FileOperation(operation)) => operation.path.clone(),
                _ => row.body.clone(),
            },
            ActivityCopyMode::Diff => match payload.as_ref() {
                Some(TimelinePayload::FileOperation(operation)) => operation
                    .canonical_patch()
                    .map(|patch| patch.text)
                    .unwrap_or_default(),
                _ => String::new(),
            },
            ActivityCopyMode::Output => match payload.as_ref() {
                Some(TimelinePayload::Command(command)) => timeline_tool_detail::output(
                    command.raw_extension.as_ref(),
                    command.output_summary.as_deref(),
                    command.exit_code,
                )
                .unwrap_or_default(),
                Some(TimelinePayload::ToolCall(_)) | Some(TimelinePayload::WebSearch(_)) => {
                    let label = locale::text("Output", "输出", "輸出");
                    details
                        .iter()
                        .find(|detail| detail.label() == label)
                        .map(|detail| detail.text())
                        .unwrap_or_default()
                }
                _ => String::new(),
            },
            ActivityCopyMode::Input => match payload.as_ref() {
                Some(TimelinePayload::Command(command)) => command.command.clone(),
                Some(TimelinePayload::ToolCall(_)) | Some(TimelinePayload::WebSearch(_)) => {
                    let label = locale::text("Input", "输入", "輸入");
                    details
                        .iter()
                        .find(|detail| detail.label() == label)
                        .map(|detail| detail.copy_text())
                        .unwrap_or_default()
                }
                _ => String::new(),
            },
            ActivityCopyMode::Details => {
                let text = vibex_ui::tool_detail::text(&details);
                if text.trim().is_empty() {
                    row.body.clone()
                } else {
                    text
                }
            }
        };
        if !text.trim().is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }
}
