//! Shared GPUI route-group form sections used by the Agent route-group dialog
//! until Phase 4 converges the remaining GPUI modal overlays.
//!
//! The Providers & Gateway workspace route-group detail and authoring views now
//! live in `crates/vibex-management-ui/src/providers/route_group.rs`.

use super::*;

/// Where the shared GPUI route-group form is drawn.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::management) enum RouteGroupFormScope {
    /// The Agent's route-group dialog.
    Dialog,
}

impl ManagementCenter {
    /// Every field of the form, without its closing commands.
    ///
    /// The dialog pins those commands below a scrolling body, so it draws the
    /// sections here and the footer separately; the page and the detail tabs
    /// keep them in one stack so the buttons follow the last field.
    pub(in crate::management) fn render_route_group_form_sections(
        &mut self,
        _scope: RouteGroupFormScope,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        ws_stack(vec![
            self.render_route_group_name_section(cx),
            self.render_route_group_members_section(cx),
            self.render_route_group_strategy_section(cx),
            self.render_route_group_limits_section(cx),
            self.render_route_group_visibility_section(cx),
        ])
    }

    fn render_route_group_name_section(&mut self, cx: &mut Context<Self>) -> AnyElement {
        // The name is the model an Agent asks for, so the field is just the
        // name: there is no second "model name" beside it for the reader to
        // reconcile. The hint says what the name doubles as.
        ws_section(
            management_locale_text("Name", "名称", "名稱"),
            None,
            None,
            ws_field(
                management_locale_text("Name", "名称", "名稱"),
                Some(management_locale_text(
                    "Agents ask for this name as if it were a model. Members may use different upstream models.",
                    "Agent 会把这个名称当作模型来请求；组内成员可以使用不同的上游模型。",
                    "Agent 會把這個名稱當作模型來請求；組內成員可以使用不同的上游模型。",
                )),
                ws_input(
                    &self.route_group_name,
                    false,
                    self.route_group_name_error.as_deref(),
                    cx,
                ),
                cx,
            ),
            cx,
        )
    }

    fn render_route_group_members_section(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let pending = self.mutation.is_some();
        let mut members = self.route_group_model_members.clone();
        let active_drag = self
            .route_member_order_drag_state
            .clone()
            .filter(|_| cx.has_active_drag());
        if let Some(drag) = active_drag.as_ref() {
            // The list follows the pointer, not the draft: the draft only moves
            // once the row is released, so dragging never writes anything.
            members.sort_by_key(|member| {
                drag.preview_ids
                    .iter()
                    .position(|id| id == member.id.as_str())
                    .unwrap_or(usize::MAX)
            });
        }
        let active_drop_target = self
            .route_member_order_drop_target
            .clone()
            .filter(|_| cx.has_active_drag());
        let mut pipeline = v_flex().w_full().min_w_0();
        for (index, member) in members.iter().enumerate() {
            let member_id = member.id.as_str();
            let drop_after = active_drop_target
                .as_ref()
                .and_then(|target| (target.member_id == member_id).then_some(target.after));
            let reorder_offset = active_drag.as_ref().and_then(|drag| {
                provider_reorder_row_offset(&drag.original_ids, &drag.preview_ids, member_id)
            });
            let reorder_animation_id =
                active_drag
                    .as_ref()
                    .zip(active_drop_target.as_ref())
                    .map(|(drag, target)| {
                        format!(
                            "route-member-reorder-{}-{}-{}-{member_id}",
                            drag.member_id, target.member_id, target.after
                        )
                    });
            pipeline = pipeline.child(self.render_workspace_route_member_editor(
                index,
                member,
                members.len(),
                pending,
                drop_after,
                reorder_offset,
                reorder_animation_id,
                cx,
            ));
        }
        if members.is_empty() {
            pipeline = pipeline.child(ws_empty_line(
                management_locale_text(
                    "Pick at least one model below.",
                    "请在下方选择至少一个模型。",
                    "請在下方選擇至少一個模型。",
                ),
                cx,
            ));
        }
        let palette = self.render_model_group_palette(pending, cx);
        let content = v_flex()
            .w_full()
            .min_w_0()
            .gap_3()
            .child(pipeline)
            .child(Separator::horizontal())
            .child(palette);
        let title = management_locale_text("Members", "成员", "成員");
        let description = management_locale_text(
            "Tried from the top. Drag a member to change its place.",
            "从上往下尝试；拖动成员即可调整顺序。",
            "從上往下嘗試；拖動成員即可調整順序。",
        );
        let count = Some(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(format!(
                    "{}/{} {}",
                    members.len(),
                    vibex_core::MAX_ROUTE_MEMBERS,
                    management_locale_text("members", "个成员", "個成員")
                ))
                .into_any_element(),
        );
        ws_section(
            title,
            Some(description),
            count,
            content.into_any_element(),
            cx,
        )
    }

    fn render_route_group_strategy_section(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let pending = self.mutation.is_some();
        let strategy = self.route_group_strategy;
        let strategy_choices = vibex_core::RouteStrategy::ALL
            .into_iter()
            .map(|strategy| (strategy.id(), strategy))
            .collect::<Vec<_>>();
        let cards = ws_choice_cards(
            "management-model-group-strategy",
            vibex_core::RouteStrategy::ALL
                .into_iter()
                .map(|strategy| {
                    (
                        strategy.id(),
                        SharedString::from(management_route_strategy_label(strategy)),
                        Some(SharedString::from(management_route_strategy_guidance(
                            strategy,
                        ))),
                    )
                })
                .collect(),
            Some(strategy.id()),
            pending,
            move |this, value, cx| {
                if let Some((_, strategy)) = strategy_choices.iter().find(|(id, _)| *id == value) {
                    this.route_group_strategy = *strategy;
                    cx.notify();
                }
            },
            cx,
        );
        let behaviour = vec![
            management_setting_row(
                management_locale_text(
                    "Keep a conversation on one member",
                    "同一对话固定成员",
                    "同一對話固定成員",
                ),
                management_locale_text(
                    "Vendors cache a prompt per account; moving a conversation loses that cache.",
                    "厂商按账号缓存提示词，换成员会丢掉缓存。",
                    "廠商按帳號快取提示詞，換成員會遺失快取。",
                ),
                Switch::new("management-model-group-pin")
                    .small()
                    .checked(self.route_group_pin)
                    .disabled(pending)
                    .on_click(cx.listener(|this, checked, _, cx| {
                        this.route_group_pin = *checked;
                        cx.notify();
                    }))
                    .into_any_element(),
                cx,
            ),
            // Shown whatever the member count, so the setting does not appear
            // and vanish as members come and go; with one member it simply
            // has nothing to switch to.
            management_setting_row(
                management_locale_text("Switch on failure", "失败时自动切换", "失敗時自動切換"),
                management_locale_text(
                    "Move to the next member without asking when the current one fails. Off asks first.",
                    "当前成员失败时，不经询问直接切换到下一个；关闭则先询问。",
                    "目前成員失敗時，不經詢問直接切換到下一個；關閉則先詢問。",
                ),
                Switch::new("management-model-group-auto-failover")
                    .small()
                    .checked(self.route_group_auto_failover)
                    .disabled(pending)
                    .on_click(cx.listener(|this, checked, _, cx| {
                        this.route_group_auto_failover = *checked;
                        cx.notify();
                    }))
                    .into_any_element(),
                cx,
            ),
        ];
        ws_section(
            management_locale_text("Strategy", "策略", "策略"),
            Some(management_locale_text(
                "How the gateway picks a member for each request.",
                "网关为每个请求挑选成员的方式。",
                "閘道為每個請求挑選成員的方式。",
            )),
            None,
            v_flex()
                .w_full()
                .gap_3()
                .child(cards)
                .child(management_settings_list(behaviour, cx))
                .into_any_element(),
            cx,
        )
    }

    fn render_route_group_limits_section(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let pending = self.mutation.is_some();
        let windows: [(&'static str, &'static str); 3] = [
            (
                vibex_core::GatewayTokenWindow::Day.id(),
                management_locale_text("Per day", "每天", "每天"),
            ),
            (
                vibex_core::GatewayTokenWindow::Week.id(),
                management_locale_text("Per week", "每周", "每週"),
            ),
            (
                vibex_core::GatewayTokenWindow::Month.id(),
                management_locale_text("Per month", "每月", "每月"),
            ),
        ];
        let window_menu = management_option_menu(
            "management-model-group-token-window",
            &windows,
            self.route_group_token_limit_window.id(),
            pending,
            cx.weak_entity(),
            |this, value, cx| {
                if let Some(window) = vibex_core::GatewayTokenWindow::ALL
                    .into_iter()
                    .find(|window| window.id() == value)
                {
                    this.route_group_token_limit_window = window;
                    cx.notify();
                }
            },
        );
        ws_section(
            management_locale_text("Limits", "限制", "限制"),
            Some(management_locale_text(
                "Leave a field empty to use the gateway's default.",
                "留空表示使用网关默认值。",
                "留空表示使用閘道預設值。",
            )),
            None,
            v_flex()
                .w_full()
                .gap_4()
                .child(ws_field_pair(
                    ws_field(
                        management_locale_text(
                            "First token timeout (s)",
                            "首 Token 超时（秒）",
                            "首 Token 逾時（秒）",
                        ),
                        Some(management_locale_text(
                            "How long to wait before moving on.",
                            "等待多久后切换到下一个成员。",
                            "等待多久後切換到下一個成員。",
                        )),
                        ws_input(&self.route_group_first_token_timeout, false, None, cx),
                        cx,
                    ),
                    ws_field(
                        management_locale_text("Patience (s)", "耐心等待（秒）", "耐心等待（秒）"),
                        Some(management_locale_text(
                            "How long to wait for a cooling member before giving up.",
                            "成员冷却时最多等待多久。",
                            "成員冷卻時最多等待多久。",
                        )),
                        ws_input(&self.route_group_patience, false, None, cx),
                        cx,
                    ),
                ))
                .child(ws_field_pair(
                    ws_field(
                        management_locale_text("Context tokens", "上下文 Token", "上下文 Token"),
                        Some(management_locale_text(
                            "Empty uses the smallest member's window.",
                            "留空使用最小成员的上下文窗口。",
                            "留空使用最小成員的上下文視窗。",
                        )),
                        ws_input(&self.route_group_context_tokens, false, None, cx),
                        cx,
                    ),
                    ws_field(
                        management_locale_text(
                            "Token ceiling (local)",
                            "Token 上限（本地）",
                            "Token 上限（本機）",
                        ),
                        Some(management_locale_text(
                            "Counted locally from what the gateway observed.",
                            "由网关按本地观测计数。",
                            "由閘道按本機觀測計數。",
                        )),
                        h_flex()
                            .w_full()
                            .items_center()
                            .gap_2()
                            .child(div().flex_1().min_w_0().child(ws_input(
                                &self.route_group_token_limit,
                                false,
                                None,
                                cx,
                            )))
                            .child(window_menu)
                            .into_any_element(),
                        cx,
                    ),
                ))
                .into_any_element(),
            cx,
        )
    }

    fn render_route_group_visibility_section(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let pending = self.mutation.is_some();
        ws_section(
            management_locale_text("Visibility", "可见性", "可見性"),
            None,
            None,
            management_settings_list(
                vec![
                    management_setting_row(
                        management_locale_text(
                            "Hide from pickers",
                            "不在选择器中显示",
                            "不在選擇器中顯示",
                        ),
                        management_locale_text(
                            "The name stays callable but is not offered in model pickers.",
                            "仍可按名称调用，但不会出现在模型选择器中。",
                            "仍可依名稱呼叫，但不會出現在模型選擇器中。",
                        ),
                        Switch::new("management-model-group-unlists")
                            .small()
                            .checked(self.route_group_unlists)
                            .disabled(pending)
                            .on_click(cx.listener(|this, checked, _, cx| {
                                this.route_group_unlists = *checked;
                                cx.notify();
                            }))
                            .into_any_element(),
                        cx,
                    ),
                    management_setting_row(
                        management_locale_text("Use as a sink", "作为兜底组合", "作為兜底組合"),
                        management_locale_text(
                            "A hidden composition other groups can fall back to.",
                            "隐藏的组合，供其他路由组兜底使用。",
                            "隱藏的組合，供其他路由組兜底使用。",
                        ),
                        Switch::new("management-model-group-sink")
                            .small()
                            .checked(self.route_group_sink)
                            .disabled(pending)
                            .on_click(cx.listener(|this, checked, _, cx| {
                                this.route_group_sink = *checked;
                                cx.notify();
                            }))
                            .into_any_element(),
                        cx,
                    ),
                ],
                cx,
            ),
            cx,
        )
    }

    /// The same closing commands, with one more at the leading edge.
    ///
    /// The dialog keeps its step-changing control beside the commit, so the
    /// reader's way back and their way forward sit on one bar instead of one
    /// floating above the form.
    pub(in crate::management) fn render_route_group_form_footer_with(
        &mut self,
        scope: RouteGroupFormScope,
        leading: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pending = self.mutation.is_some();
        let editing = self.route_group_editing_id.is_some();
        let enabled = self
            .route_group_model_members
            .iter()
            .filter(|member| member.enabled)
            .count();
        let _ = scope;
        let cancel = Button::new("management-model-group-cancel")
            .ghost()
            .label(management_locale_text("Cancel", "取消", "取消"))
            .disabled(pending)
            .on_click(cx.listener(|this, _, window, cx| {
                this.close_route_group_editor(cx);
                if window.has_active_dialog(cx) {
                    window.close_dialog(cx);
                }
            }));
        ws_form_footer_with_leading(
            self.error.clone(),
            leading,
            vec![
                cancel.into_any_element(),
                Button::new("management-model-group-save")
                    .primary()
                    .label(if editing {
                        management_locale_text("Save", "保存", "儲存")
                    } else {
                        management_locale_text("Create route group", "创建路由组", "建立路由組")
                    })
                    .loading(pending)
                    .disabled(pending || enabled == 0)
                    .on_click(cx.listener(|this, _, window, cx| this.save_route_group(window, cx)))
                    .into_any_element(),
            ],
            cx,
        )
    }

    /// One editable member: its grip, place, identity, and the controls that
    /// change it, in fixed lanes so the rows line up.
    ///
    /// The caller passes the drag it is a part of — where the row would land and
    /// how far it has travelled — so the row stays a plain function of the
    /// draft's order plus the live drag.
    #[allow(clippy::too_many_arguments)]
    fn render_workspace_route_member_editor(
        &self,
        index: usize,
        member: &vibex_core::ModelRouteMember,
        count: usize,
        pending: bool,
        drop_after: Option<bool>,
        reorder_offset: Option<isize>,
        reorder_animation_id: Option<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let profile = self
            .providers
            .iter()
            .find(|profile| profile.id == member.model_provider_profile_id);
        let provider_name = profile
            .map(|profile| profile.display_name.clone())
            .unwrap_or_else(|| {
                management_locale_text("Missing Provider", "供应商已不存在", "供應商已不存在")
                    .to_string()
            });
        let member_id = member.id.as_str().to_string();
        // The row is drawn at its dragged place while the draft still holds the
        // old order, so every control addresses the member by id rather than by
        // the position it happens to be painted at.
        let draft_index = self
            .route_group_model_members
            .iter()
            .position(|draft| draft.id == member.id)
            .unwrap_or(index);
        let drag_payload = RouteMemberOrderDrag {
            member_id: member_id.clone(),
            provider: profile.cloned(),
            provider_name: provider_name.clone(),
            model_id: member.model_id.clone(),
            enabled: member.enabled,
        };
        let drag_entity = cx.weak_entity();
        let drag_member_id = member_id.clone();
        let release_member_id = member_id.clone();
        let release_out_member_id = member_id.clone();
        let move_member_id = member_id.clone();
        let drag_handle = div()
            .id(SharedString::from(format!(
                "management-model-group-grip-{member_id}"
            )))
            .flex_none()
            .w(px(24.0))
            .h(px(MANAGEMENT_ROUTE_MEMBER_ROW_HEIGHT))
            .flex()
            .items_center()
            .justify_center()
            .cursor_grab()
            .tooltip(move |window, cx| {
                Tooltip::new(management_locale_text(
                    "Drag to reorder members",
                    "拖动调整成员顺序",
                    "拖動調整成員順序",
                ))
                .build(window, cx)
            })
            .child(
                Icon::default()
                    .path("icons/vibex/grip-vertical.svg")
                    .size(px(16.0))
                    .text_color(cx.theme().muted_foreground.opacity(0.65)),
            )
            // A drop lands on a row, but a release outside every row still ends
            // on the preview the pointer left behind.
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    this.finish_route_member_drag(&release_member_id, cx);
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    this.finish_route_member_drag(&release_out_member_id, cx);
                }),
            )
            .on_drag(drag_payload, move |drag, cursor_offset, _, cx| {
                cx.stop_propagation();
                let _ = drag_entity.update(cx, |this, cx| {
                    this.start_route_member_drag(&drag_member_id, f32::from(cursor_offset.y), cx);
                });
                cx.new(|_| drag.clone())
            });
        let effort = member.reasoning_effort.clone().unwrap_or_default();
        let center = cx.weak_entity();
        let effort_menu = Button::new(SharedString::from(format!(
            "management-model-group-effort-{member_id}"
        )))
        .xsmall()
        .ghost()
        .label(route_group_effort_label(&effort))
        .tooltip(management_locale_text(
            "Reasoning effort for this member",
            "该成员的推理档位",
            "該成員的推理檔位",
        ))
        .accessibility_label(management_locale_text(
            "Reasoning effort for this member",
            "该成员的推理档位",
            "該成員的推理檔位",
        ))
        .dropdown_caret(true)
        .disabled(pending)
        .dropdown_menu(move |mut menu, _, _| {
            for (value, label) in [
                (
                    "",
                    management_locale_text("Inherit effort", "继承推理档位", "繼承推理檔位"),
                ),
                ("low", management_locale_text("Low", "低", "低")),
                ("medium", management_locale_text("Medium", "中", "中")),
                ("high", management_locale_text("High", "高", "高")),
                (
                    "xhigh",
                    management_locale_text("Extra high", "极高", "極高"),
                ),
                ("max", management_locale_text("Max", "最高", "最高")),
            ] {
                let center = center.clone();
                let checked = value == effort;
                menu = menu.item(PopupMenuItem::new(label).checked(checked).on_click(
                    move |_, _, cx| {
                        center
                            .update(cx, |this, cx| {
                                this.set_route_group_model_effort(
                                    draft_index,
                                    value.to_string(),
                                    cx,
                                )
                            })
                            .ok();
                    },
                ));
            }
            menu
        });
        let mark = h_flex()
            .flex_none()
            .items_center()
            .gap_2()
            .child(
                div()
                    .w(rems(1.25))
                    .text_xs()
                    .font_semibold()
                    .text_color(cx.theme().muted_foreground)
                    .child((index + 1).to_string()),
            )
            .child(match profile {
                Some(profile) => provider_logo_mark(profile, px(24.0), cx),
                None => ws_icon_mark(
                    "icons/vibex/database.svg",
                    px(24.0),
                    Some(cx.theme().warning),
                    cx,
                ),
            })
            .into_any_element();
        let member_weight = member.weight;
        let weight_center = cx.weak_entity();
        let weight_menu = Button::new(SharedString::from(format!(
            "management-model-group-weight-{member_id}"
        )))
        .xsmall()
        .ghost()
        .label(format!("×{}", member.weight))
        .tooltip(management_locale_text(
            "Weight for this member",
            "该成员的权重",
            "該成員的權重",
        ))
        .accessibility_label(management_locale_text(
            "Weight for this member",
            "该成员的权重",
            "該成員的權重",
        ))
        .dropdown_caret(true)
        .disabled(pending)
        .dropdown_menu(move |mut menu, _, _| {
            for weight in [1, 2, 3, 5] {
                let center = weight_center.clone();
                menu = menu.item(
                    PopupMenuItem::new(format!("×{weight}"))
                        .checked(member_weight == weight)
                        .on_click(move |_, _, cx| {
                            center
                                .update(cx, |this, cx| {
                                    this.set_route_group_model_weight(draft_index, weight, cx)
                                })
                                .ok();
                        }),
                );
            }
            menu
        });
        let trailing = h_flex()
            .items_center()
            .gap_2()
            .child(
                h_flex()
                    .items_center()
                    .gap_1()
                    .child(weight_menu)
                    .child(effort_menu)
                    .child(
                        Switch::new(SharedString::from(format!(
                            "management-model-group-enabled-{member_id}"
                        )))
                        .small()
                        .checked(member.enabled)
                        .tooltip(if member.enabled {
                            management_locale_text(
                                "Skip this member when routing",
                                "路由时跳过该成员",
                                "路由時跳過該成員",
                            )
                        } else {
                            management_locale_text(
                                "Use this member when routing",
                                "路由时使用该成员",
                                "路由時使用該成員",
                            )
                        })
                        .disabled(pending)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.toggle_route_group_model_enabled(draft_index, cx)
                        })),
                    ),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap_0p5()
                    .child(
                        Button::new(SharedString::from(format!(
                            "management-model-group-up-{member_id}"
                        )))
                        .xsmall()
                        .ghost()
                        .icon(IconName::ArrowUp)
                        .tooltip(management_locale_text("Move up", "上移", "上移"))
                        .accessibility_label(management_locale_text("Move up", "上移", "上移"))
                        .disabled(pending || draft_index == 0)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.move_route_group_model_member(draft_index, true, cx)
                        })),
                    )
                    .child(
                        Button::new(SharedString::from(format!(
                            "management-model-group-down-{member_id}"
                        )))
                        .xsmall()
                        .ghost()
                        .icon(IconName::ArrowDown)
                        .tooltip(management_locale_text("Move down", "下移", "下移"))
                        .accessibility_label(management_locale_text("Move down", "下移", "下移"))
                        .disabled(pending || draft_index + 1 >= count)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.move_route_group_model_member(draft_index, false, cx)
                        })),
                    ),
            )
            .child(
                Button::new(SharedString::from(format!(
                    "management-model-group-remove-{member_id}"
                )))
                .xsmall()
                .ghost()
                .icon(Icon::default().path("icons/vibex/trash-2.svg"))
                .tooltip(management_locale_text(
                    "Remove member",
                    "移除成员",
                    "移除成員",
                ))
                .accessibility_label(management_locale_text(
                    "Remove member",
                    "移除成员",
                    "移除成員",
                ))
                .disabled(pending)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.remove_route_group_model_member(draft_index, cx)
                })),
            )
            .into_any_element();
        let dragging = self
            .route_member_order_drag_state
            .as_ref()
            .is_some_and(|state| state.member_id == member_id);
        let row = h_flex()
            .id(SharedString::from(format!(
                "management-model-group-member-{member_id}"
            )))
            .relative()
            .w_full()
            .min_w_0()
            .items_center()
            .gap_3()
            .py_2p5()
            .when(index > 0, |row| {
                row.border_t_1()
                    .border_color(cx.theme().border.opacity(0.6))
            })
            .when_some(drop_after, |row, after| {
                row.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .h(px(2.0))
                        .bg(cx.theme().drag_border)
                        .map(|line| if after { line.bottom_0() } else { line.top_0() }),
                )
            })
            .when(dragging, |row| row.opacity(0.45))
            .on_drag_move(cx.listener(
                move |this, event: &DragMoveEvent<RouteMemberOrderDrag>, _, cx| {
                    let drag = event.drag(cx).clone();
                    let position = event.event.position;
                    let inside_target = position.x >= event.bounds.left() - px(24.0)
                        && position.x <= event.bounds.right() + px(24.0)
                        && position.y >= event.bounds.top() - px(2.0)
                        && position.y <= event.bounds.bottom() + px(2.0);
                    let next = (inside_target && drag.member_id != move_member_id).then_some(
                        RouteMemberOrderDropTarget {
                            member_id: move_member_id.clone(),
                            after: position.y >= event.bounds.center().y,
                        },
                    );
                    if let Some(next) = next {
                        this.preview_route_member_reorder(&drag, &next.member_id, next.after, cx);
                    }
                },
            ))
            .on_drop(
                cx.listener(move |this, drag: &RouteMemberOrderDrag, _, cx| {
                    this.finish_route_member_drag(&drag.member_id, cx);
                }),
            )
            .child(drag_handle)
            .child(mark)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .when(!member.enabled, |text| {
                                text.text_color(cx.theme().muted_foreground)
                            })
                            .child(provider_name),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(ws_mono_fact(member.model_id.clone(), cx)),
                    ),
            )
            .child(h_flex().flex_none().items_center().gap_2().child(trailing));
        if let (Some(offset), Some(animation_id)) = (reorder_offset, reorder_animation_id) {
            Transition::new(Duration::from_millis(
                MANAGEMENT_PROVIDER_REORDER_ANIMATION_MS,
            ))
            .ease(ease_out_cubic)
            .slide_y(
                px(offset as f32 * MANAGEMENT_ROUTE_MEMBER_ROW_HEIGHT),
                px(0.0),
            )
            .apply(row, animation_id)
            .into_any_element()
        } else {
            row.into_any_element()
        }
    }
}
