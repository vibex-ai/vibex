//! Borderless tonal Model Sources card for an Agent detail view:
//! - Default model source summary + stale-default repair banner
//! - Ordered Route Groups subsection (reorder, set default, edit, unbind, empty invite)
//! - Ordered Providers subsection (reorder, set default, edit shared, edit profile,
//!   duplicate, test, delete, empty invite)

use std::sync::Arc;

use nsh_base::button;
use nsh_core::prelude::*;
use vibex_nsh_ui::{
    NshLocale, NshTheme, brand_mark_slot, callout_banner, icon_btn, icons, mix_hsla, muted_pill,
    primary_btn, reorder_controls, secondary_btn, section_card, spinning_icon_btn, status_badge,
    tonal_tile, tonal_tooltip, with_alpha,
};

use crate::{
    bridge::{
        AgentProviderProfileItem, AgentRouteGroupItem, ManagementBridge, ManagementCommand,
        SelectedAgentDetailView, reorder_ids_by_step,
    },
    overlays::ConfirmModalState,
};

/// Render the borderless Model Sources / Provider Configuration card.
pub fn render_agent_sources_card(
    detail: &SelectedAgentDetailView,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let agent_id = detail.id.clone();
    let disabled = detail.mutating;

    // ── Header Actions (Import native config + Add configuration) ────────────
    let mut header_actions = view().flex_row().items_center().gap(px(6.0));

    if detail.supports_native_provider_import {
        let b = bridge.clone();
        let id = agent_id.clone();
        let tip = locale.tr(
            "Import native configuration",
            "导入原生配置",
            "匯入原生設定",
        );
        header_actions = header_actions.child(view().tooltip(tonal_tooltip(tip, theme)).child(
            secondary_btn(
                locale.tr("Import", "导入", "匯入"),
                Some(icons::import()),
                disabled,
                true,
                28.0,
                theme,
                move || {
                    b.send(ManagementCommand::OpenAgentNativeImport {
                        agent_id: id.clone(),
                    });
                },
            ),
        ));
    }

    {
        let b = bridge.clone();
        let id = agent_id.clone();
        let tip = locale.tr("Add configuration", "添加配置", "新增設定");
        header_actions =
            header_actions.child(view().tooltip(tonal_tooltip(tip, theme)).child(primary_btn(
                locale.tr("Add", "添加", "新增"),
                Some(icons::plus()),
                disabled,
                28.0,
                theme,
                move || {
                    b.send(ManagementCommand::OpenAgentProfileCreator {
                        agent_id: id.clone(),
                        route_groups_tab: false,
                    });
                },
            )));
    }

    // ── Body ─────────────────────────────────────────────────────────────────
    let mut body = view().w_full().p(px(12.0)).flex_col().gap(px(14.0));

    // 1. Default model source summary + stale warning
    body = body.child(render_default_source_block(
        detail,
        disabled,
        locale,
        theme,
        bridge.clone(),
    ));

    // 2. Route Groups subsection
    body = body.child(render_route_groups_section(
        detail,
        disabled,
        locale,
        theme,
        bridge.clone(),
    ));

    // 3. Providers subsection
    body = body.child(render_providers_section(
        detail,
        confirm_modal,
        disabled,
        locale,
        theme,
        bridge,
    ));

    section_card(
        Some(locale.tr("Model sources", "模型来源", "模型來源")),
        Some(locale.tr(
            "Choose default model routing groups and provider configurations used by this Agent.",
            "管理此 Agent 使用的默认模型路由组与供应商配置。",
            "管理此 Agent 使用的預設模型路由組與供應商設定。",
        )),
        Some(header_actions.into_element()),
        vec![body.into_element()],
        theme,
    )
    .into_element()
}

fn render_default_source_block(
    detail: &SelectedAgentDetailView,
    disabled: bool,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let ds = &detail.default_source;
    let mut col = view().w_full().flex_col().gap(px(8.0));

    let mut summary_row = tonal_tile(theme)
        .px(px(12.0))
        .py(px(10.0))
        .flex_row()
        .items_center()
        .justify_between()
        .flex_wrap()
        .gap(px(8.0))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_col()
                .gap(px(2.0))
                .child(
                    text(locale.tr("Default model source", "默认模型来源", "預設模型來源"))
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_muted),
                )
                .child(
                    text(ds.effective_summary.clone())
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg)
                        .truncate(),
                ),
        );

    if let Some(badge) = ds.effective_kind_badge.as_deref() {
        summary_row = summary_row.child(status_badge(badge, theme.primary));
    }
    col = col.child(summary_row);

    if let Some(warning) = ds.stale_warning.as_deref() {
        let clear_action = if ds.can_clear_stale {
            let b = bridge;
            let agent_id = detail.id.clone();
            Some(secondary_btn(
                locale.tr("Clear saved default", "清除已保存默认", "清除已儲存預設"),
                None,
                disabled,
                true,
                26.0,
                theme,
                move || {
                    b.send(ManagementCommand::ClearAgentDefaultModelSource {
                        agent_id: agent_id.clone(),
                    });
                },
            ))
        } else {
            None
        };
        col = col.child(callout_banner(
            icons::alert_triangle(),
            warning.to_string(),
            theme.warning,
            clear_action,
            theme,
        ));
    }

    col.into_element()
}

fn render_route_groups_section(
    detail: &SelectedAgentDetailView,
    disabled: bool,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let mut section = view().w_full().flex_col().gap(px(8.0)).child(
        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        svg(icons::route())
                            .size(px(13.5))
                            .text_color(theme.fg_secondary),
                    )
                    .child(
                        text(locale.tr("Route groups", "路由组", "路由組"))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg),
                    ),
            )
            .child(muted_pill(
                detail.route_groups.len().to_string(),
                true,
                theme,
            )),
    );

    if detail.route_groups.is_empty() {
        let b = bridge;
        let id = detail.id.clone();
        section = section.child(empty_invitation_tile(
            icons::route(),
            locale.tr("Bind a route group", "绑定模型路由组", "綁定模型路由組"),
            locale.tr(
                "Route requests across multiple providers with failover or load balancing.",
                "通过路由组在多个模型供应商之间自动容灾或负载均衡。",
                "透過路由組在多個模型供應商之間自動容災或負載均衡。",
            ),
            disabled,
            theme,
            move || {
                b.send(ManagementCommand::OpenAgentProfileCreator {
                    agent_id: id.clone(),
                    route_groups_tab: true,
                });
            },
        ));
        return section.into_element();
    }

    let all_ids: Vec<String> = detail.route_groups.iter().map(|g| g.id.clone()).collect();
    let count = detail.route_groups.len();

    for (idx, group) in detail.route_groups.iter().enumerate() {
        section = section.child(render_route_group_row(
            &detail.id,
            group,
            idx,
            count,
            &all_ids,
            detail.selected_route_group_id.as_deref() == Some(group.id.as_str()),
            disabled,
            locale,
            theme,
            bridge.clone(),
        ));
    }

    section.into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_route_group_row(
    agent_id: &str,
    group: &AgentRouteGroupItem,
    index: usize,
    total: usize,
    all_ids: &[String],
    selected: bool,
    disabled: bool,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let base_bg = if selected {
        with_alpha(theme.primary, if theme.dark { 0.18 } else { 0.10 })
    } else {
        theme.nested_tile_bg()
    };
    let hover_bg = if selected {
        with_alpha(theme.primary, if theme.dark { 0.24 } else { 0.15 })
    } else {
        mix_hsla(base_bg, theme.fg, if theme.dark { 0.06 } else { 0.035 })
    };

    let mut badges = view().flex_row().items_center().flex_wrap().gap(px(5.0));
    if group.is_default {
        badges = badges.child(status_badge(
            locale.tr("Default", "默认", "預設"),
            theme.primary,
        ));
    }
    if !group.enabled {
        badges = badges.child(status_badge(
            locale.tr("Disabled", "已停用", "已停用"),
            theme.warning,
        ));
    }
    if !group.shared_agent_names.is_empty() {
        badges = badges.child(muted_pill(
            locale.tr_fmt(
                "Shared ({count})",
                "共享 ({count})",
                "共用 ({count})",
                &[("count", group.shared_agent_names.len().to_string())],
            ),
            false,
            theme,
        ));
    }

    let model_text = text(group.model_summary.clone())
        .text_size(px(11.5))
        .text_color(theme.fg_muted)
        .truncate();
    let model_line = if let Some(tip) = group.model_tooltip.as_deref() {
        view()
            .min_w(px(0.0))
            .tooltip(tonal_tooltip(tip, theme))
            .child(model_text)
    } else {
        view().min_w(px(0.0)).child(model_text)
    };

    // Row actions
    let mut actions = view()
        .flex_row()
        .items_center()
        .flex_shrink_0()
        .gap(px(4.0));

    if total > 1 {
        let up_ids = reorder_ids_by_step(all_ids, index, true);
        let down_ids = reorder_ids_by_step(all_ids, index, false);
        let b_up = bridge.clone();
        let b_down = bridge.clone();
        let aid_up = agent_id.to_string();
        let aid_down = agent_id.to_string();
        actions = actions.child(reorder_controls(
            up_ids.is_some() && !disabled,
            down_ids.is_some() && !disabled,
            false,
            theme,
            move || {
                if let Some(ordered) = up_ids.clone() {
                    b_up.send(ManagementCommand::ReorderAgentRouteGroups {
                        agent_id: aid_up.clone(),
                        ordered_route_ids: ordered,
                    });
                }
            },
            move || {
                if let Some(ordered) = down_ids.clone() {
                    b_down.send(ManagementCommand::ReorderAgentRouteGroups {
                        agent_id: aid_down.clone(),
                        ordered_route_ids: ordered,
                    });
                }
            },
        ));
    }

    if !group.is_default {
        let b = bridge.clone();
        let aid = agent_id.to_string();
        let rid = group.id.clone();
        let tip = locale.tr("Set as default", "设为默认", "設為預設");
        actions = actions.child(view().tooltip(tonal_tooltip(tip, theme)).child(icon_btn(
            icons::star(),
            26.0,
            13.0,
            theme.fg_secondary,
            disabled || !group.enabled,
            theme,
            move || {
                b.send(ManagementCommand::SetAgentDefaultRouteGroup {
                    agent_id: aid.clone(),
                    route_id: rid.clone(),
                });
            },
        )));
    }

    {
        let b = bridge.clone();
        let rid = group.id.clone();
        let tip = locale.tr("Edit route group", "编辑路由组", "編輯路由組");
        actions = actions.child(view().tooltip(tonal_tooltip(tip, theme)).child(icon_btn(
            icons::pencil(),
            26.0,
            13.0,
            theme.fg_secondary,
            disabled,
            theme,
            move || {
                b.send(ManagementCommand::EditAgentRouteGroup {
                    route_id: rid.clone(),
                });
            },
        )));
    }

    {
        let b = bridge.clone();
        let rid = group.id.clone();
        let tip = locale.tr(
            "Stop using in this Agent",
            "从此 Agent 解绑",
            "從此 Agent 解除綁定",
        );
        actions = actions.child(view().tooltip(tonal_tooltip(tip, theme)).child(icon_btn(
            icons::x_mark(),
            26.0,
            13.0,
            theme.danger,
            disabled,
            theme,
            move || {
                b.send(ManagementCommand::UnbindAgentRouteGroup {
                    route_id: rid.clone(),
                });
            },
        )));
    }

    let b_select = bridge;
    let rid_select = group.id.clone();

    view()
        .w_full()
        .rounded(px(10.0))
        .bg(base_bg)
        .px(px(10.0))
        .py(px(9.0))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .transition_colors()
        .duration(110.0)
        .ease_out()
        .hover(move |s| s.bg(hover_bg))
        .cursor_pointer()
        .on_press(move || {
            b_select.send(ManagementCommand::SelectAgentRouteGroup {
                route_id: rid_select.clone(),
            });
        })
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .child(
                    view()
                        .size(px(28.0))
                        .flex_shrink_0()
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .child(svg(icons::route()).size(px(20.0)).text_color(
                            if group.is_default {
                                theme.primary
                            } else {
                                theme.fg_secondary
                            },
                        )),
                )
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .overflow_hidden()
                        .flex_col()
                        .gap(px(3.0))
                        .child(
                            view()
                                .w_full()
                                .min_w(px(0.0))
                                .overflow_hidden()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    text(group.display_name.clone())
                                        .flex_shrink(1.0)
                                        .min_w(px(0.0))
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.fg)
                                        .truncate(),
                                )
                                .child(view().flex_shrink_0().child(badges)),
                        )
                        .child(model_line),
                ),
        )
        .child(
            view()
                .flex_shrink_0()
                .on_press(|_: &PressEvent| {})
                .child(actions),
        )
        .into_element()
}

fn render_providers_section(
    detail: &SelectedAgentDetailView,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    disabled: bool,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let mut section = view().w_full().flex_col().gap(px(8.0)).child(
        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        svg(icons::server())
                            .size(px(13.5))
                            .text_color(theme.fg_secondary),
                    )
                    .child(
                        text(locale.tr("Providers", "模型供应商", "模型供應商"))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg),
                    ),
            )
            .child(muted_pill(
                detail.provider_profiles.len().to_string(),
                true,
                theme,
            )),
    );

    if detail.provider_profiles.is_empty() {
        let b = bridge;
        let id = detail.id.clone();
        section = section.child(empty_invitation_tile(
            icons::plus(),
            locale.tr(
                "Add a Provider configuration",
                "添加模型供应商配置",
                "新增模型供應商設定",
            ),
            locale.tr(
                "Connect an API key or custom model endpoint directly to this Agent.",
                "为此 Agent 绑定 API 密钥或自定义模型端点。",
                "為此 Agent 綁定 API 金鑰或自訂模型端點。",
            ),
            disabled,
            theme,
            move || {
                b.send(ManagementCommand::OpenAgentProfileCreator {
                    agent_id: id.clone(),
                    route_groups_tab: false,
                });
            },
        ));
        return section.into_element();
    }

    let all_ids: Vec<String> = detail
        .provider_profiles
        .iter()
        .map(|p| p.id.clone())
        .collect();
    let count = detail.provider_profiles.len();

    for (idx, profile) in detail.provider_profiles.iter().enumerate() {
        section = section.child(render_provider_profile_row(
            &detail.id,
            profile,
            idx,
            count,
            &all_ids,
            detail.selected_profile_id.as_deref() == Some(profile.id.as_str()),
            confirm_modal,
            disabled,
            locale,
            theme,
            bridge.clone(),
        ));
    }

    section.into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_provider_profile_row(
    agent_id: &str,
    profile: &AgentProviderProfileItem,
    index: usize,
    total: usize,
    all_ids: &[String],
    selected: bool,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    disabled: bool,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let base_bg = if selected {
        with_alpha(theme.primary, if theme.dark { 0.18 } else { 0.10 })
    } else {
        theme.nested_tile_bg()
    };
    let hover_bg = if selected {
        with_alpha(theme.primary, if theme.dark { 0.24 } else { 0.15 })
    } else {
        mix_hsla(base_bg, theme.fg, if theme.dark { 0.06 } else { 0.035 })
    };

    let subtitle = if profile.model_count > 0 {
        locale.tr_fmt(
            "{endpoint} · {count} models",
            "{endpoint} · {count} 个模型",
            "{endpoint} · {count} 個模型",
            &[
                ("endpoint", profile.endpoint_summary.clone()),
                ("count", profile.model_count.to_string()),
            ],
        )
    } else {
        profile.endpoint_summary.clone()
    };

    let mut actions = view()
        .flex_row()
        .items_center()
        .flex_shrink_0()
        .gap(px(4.0));

    if total > 1 {
        let up_ids = reorder_ids_by_step(all_ids, index, true);
        let down_ids = reorder_ids_by_step(all_ids, index, false);
        let b_up = bridge.clone();
        let b_down = bridge.clone();
        let aid_up = agent_id.to_string();
        let aid_down = agent_id.to_string();
        actions = actions.child(reorder_controls(
            up_ids.is_some() && !disabled,
            down_ids.is_some() && !disabled,
            false,
            theme,
            move || {
                if let Some(ordered) = up_ids.clone() {
                    b_up.send(ManagementCommand::ReorderAgentProviderProfiles {
                        agent_id: aid_up.clone(),
                        ordered_profile_ids: ordered,
                    });
                }
            },
            move || {
                if let Some(ordered) = down_ids.clone() {
                    b_down.send(ManagementCommand::ReorderAgentProviderProfiles {
                        agent_id: aid_down.clone(),
                        ordered_profile_ids: ordered,
                    });
                }
            },
        ));
    }

    if !profile.is_default {
        let b = bridge.clone();
        let aid = agent_id.to_string();
        let pid = profile.id.clone();
        let tip = locale.tr("Set as default", "设为默认", "設為預設");
        actions = actions.child(view().tooltip(tonal_tooltip(tip, theme)).child(icon_btn(
            icons::star(),
            26.0,
            13.0,
            theme.fg_secondary,
            disabled,
            theme,
            move || {
                b.send(ManagementCommand::SetAgentDefaultProviderProfile {
                    agent_id: aid.clone(),
                    profile_id: pid.clone(),
                });
            },
        )));
    }

    if let Some(shared_id) = profile.shared_provider_id.clone() {
        let b = bridge.clone();
        let tip = locale.tr("Edit shared Provider", "编辑共享供应商", "編輯共用供應商");
        actions = actions.child(view().tooltip(tonal_tooltip(tip, theme)).child(icon_btn(
            icons::sliders(),
            26.0,
            13.0,
            theme.fg_secondary,
            disabled,
            theme,
            move || {
                b.send(ManagementCommand::EditAgentSharedProvider {
                    shared_provider_id: shared_id.clone(),
                });
            },
        )));
    }

    {
        let b = bridge.clone();
        let pid = profile.id.clone();
        let tip = locale.tr("Edit configuration", "编辑配置", "編輯設定");
        actions = actions.child(view().tooltip(tonal_tooltip(tip, theme)).child(icon_btn(
            icons::pencil(),
            26.0,
            13.0,
            theme.fg_secondary,
            disabled,
            theme,
            move || {
                b.send(ManagementCommand::EditAgentProviderProfile {
                    profile_id: pid.clone(),
                });
            },
        )));
    }

    {
        let b = bridge.clone();
        let pid = profile.id.clone();
        let tip = locale.tr("Duplicate", "复制副本", "複製副本");
        actions = actions.child(view().tooltip(tonal_tooltip(tip, theme)).child(icon_btn(
            icons::copy(),
            26.0,
            13.0,
            theme.fg_secondary,
            disabled,
            theme,
            move || {
                b.send(ManagementCommand::DuplicateAgentProviderProfile {
                    profile_id: pid.clone(),
                });
            },
        )));
    }

    {
        let b = bridge.clone();
        let pid = profile.id.clone();
        let tip = locale.tr("Test connection", "测试连接", "測試連線");
        actions = actions.child(view().tooltip(tonal_tooltip(tip, theme)).child(
            spinning_icon_btn(
                icons::activity(),
                26.0,
                13.0,
                theme.fg_secondary,
                profile.testing,
                disabled || profile.testing,
                theme,
                move || {
                    b.send(ManagementCommand::TestAgentProviderProfile {
                        profile_id: pid.clone(),
                    });
                },
            ),
        ));
    }

    {
        let pid = profile.id.clone();
        let name = profile.display_name.clone();
        let tip = locale.tr("Delete configuration", "删除配置", "刪除設定");
        actions = actions.child(view().tooltip(tonal_tooltip(tip, theme)).child(icon_btn(
            icons::trash(),
            26.0,
            13.0,
            theme.danger,
            disabled,
            theme,
            move || {
                confirm_modal.set(Some(ConfirmModalState::DeleteProviderProfile {
                    id: pid.clone(),
                    name: name.clone(),
                }));
            },
        )));
    }

    let mut info_col = view()
        .flex_1()
        .min_w(px(0.0))
        .overflow_hidden()
        .flex_col()
        .gap(px(3.0))
        .child(
            view()
                .w_full()
                .min_w(px(0.0))
                .overflow_hidden()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(
                    text(profile.display_name.clone())
                        .flex_shrink(1.0)
                        .min_w(px(0.0))
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg)
                        .truncate(),
                )
                .child(if profile.is_default {
                    view()
                        .flex_shrink_0()
                        .child(status_badge(
                            locale.tr("Default", "默认", "預設"),
                            theme.primary,
                        ))
                        .into_element()
                } else {
                    view().size(px(0.0)).into_element()
                }),
        )
        .child(
            text(subtitle)
                .w_full()
                .min_w(px(0.0))
                .text_size(px(11.5))
                .text_color(theme.fg_muted)
                .truncate(),
        );

    if let Some((msg, failed)) = profile.test_status.as_ref() {
        info_col = info_col.child(
            text(msg.clone())
                .w_full()
                .min_w(px(0.0))
                .text_size(px(11.0))
                .text_color(if *failed { theme.danger } else { theme.success })
                .truncate(),
        );
    }

    let b_select = bridge;
    let pid_select = profile.id.clone();

    view()
        .w_full()
        .rounded(px(10.0))
        .bg(base_bg)
        .px(px(10.0))
        .py(px(9.0))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .transition_colors()
        .duration(110.0)
        .ease_out()
        .hover(move |s| s.bg(hover_bg))
        .cursor_pointer()
        .on_press(move || {
            b_select.send(ManagementCommand::SelectAgentProviderProfile {
                profile_id: pid_select.clone(),
            });
        })
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .child(brand_mark_slot(
                    &profile.brand_identity,
                    true,
                    32.0,
                    18.0,
                    theme,
                ))
                .child(info_col),
        )
        .child(
            view()
                .flex_shrink_0()
                .on_press(|_: &PressEvent| {})
                .child(actions),
        )
        .into_element()
}

fn empty_invitation_tile(
    icon: nsh_core::element::ImageSrc,
    title: &str,
    subtitle: &str,
    disabled: bool,
    theme: NshTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let base_bg = theme.nested_tile_bg();
    let hover_bg = mix_hsla(base_bg, theme.fg, if theme.dark { 0.06 } else { 0.04 });

    button()
        .disabled(disabled)
        .on_press(on_press)
        .w_full()
        .p(px(12.0))
        .rounded(px(10.0))
        .bg(base_bg)
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .transition_colors()
        .duration(110.0)
        .ease_out()
        .hover(move |s| s.bg(hover_bg))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .child(
                    view()
                        .size(px(28.0))
                        .flex_shrink_0()
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .child(svg(icon).size(px(20.0)).text_color(theme.primary)),
                )
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            text(title.to_string())
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg),
                        )
                        .child(
                            text(subtitle.to_string())
                                .text_size(px(11.0))
                                .text_color(theme.fg_muted),
                        ),
                ),
        )
        .child(
            svg(icons::chevron_right())
                .size(px(14.0))
                .flex_shrink_0()
                .text_color(theme.fg_muted),
        )
        .into_element()
}
