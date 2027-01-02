//! Route Group detail workbench (Overview, Members, Settings) and full-pane
//! Create Route Group authoring view.
//!
//! Three-tier surface hierarchy with 1px soft hairlines inside a 1160px
//! centered detail stage — zero price/cost/quota or remaining-% displays.

use std::sync::Arc;

use nsh_base::button;
use nsh_core::prelude::*;
use vibex_core::{GatewayTokenWindow, ProviderReasoningEffortLevel, RouteStrategy};
use vibex_nsh_ui::{
    NshLocale, NshTheme, SegmentItem, UnderlineTabItem, accent_cta_btn, centered_stage, danger_btn,
    ghost_btn, icon_btn, icons, muted_pill, primary_btn, reorder_controls, search_bar,
    secondary_btn, section_card, segmented_control, status_pill, text_field, toggle_switch,
    tonal_card, tonal_tile, tonal_tooltip, underline_tabs, with_alpha,
};

use crate::{
    bridge::{
        MAX_ROUTE_GROUP_MEMBERS, ManagementBridge, ManagementCommand, ManagementSnapshot,
        RouteGroupDetailTab, RouteGroupFormSubmit, RouteGroupMemberSubmit, RouteGroupMemberView,
        RoutePaletteProviderView, RoutePaletteSuggestionView, RouteTemplateKind,
        reasoning_effort_label,
    },
    overlays::ConfirmModalState,
    providers::{
        ProvidersLocalState, RouteGroupFormSignals, strategy_description, strategy_label,
        token_window_label, ws_agent_bindings_section, ws_bare_provider_mark, ws_header_icon_plate,
        ws_kpi_strip, ws_page_header, ws_stat_tile, ws_traffic_card,
    },
    shared::PROVIDERS_STAGE_MAX_WIDTH,
};

const WEIGHT_CHOICES: [u32; 4] = [1, 2, 3, 5];

/// Render the selected Route Group detail page (Overview / Members / Settings).
pub fn render_route_group_detail(
    snap: Arc<ManagementSnapshot>,
    local: ProvidersLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let Some(detail) = snap.providers_section.selected_route_group.clone() else {
        return view().size(px(0.0)).into_element();
    };
    let locale = snap.locale;
    let busy = snap.providers_section.busy;
    let active_tab = snap.providers_section.route_group_tab;

    // ── Sticky Identity Header ───────────────────────────────────────────
    let mut title_row = view()
        .w_full()
        .min_w(px(0.0))
        .overflow_hidden()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(
            text(detail.display_name.clone())
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .text_size(px(18.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg)
                .truncate(),
        );
    if !detail.enabled {
        title_row = title_row.child(muted_pill(
            locale.tr("Off", "已停用", "已停用"),
            false,
            theme,
        ));
    }
    if detail.hidden {
        title_row = title_row.child(muted_pill(
            locale.tr("Hidden", "已隐藏", "已隱藏"),
            false,
            theme,
        ));
    }

    let facts = vec![
        text(locale.tr_fmt(
            "{enabled}/{total} members",
            "{enabled}/{total} 个成员",
            "{enabled}/{total} 個成員",
            &[
                ("enabled", detail.enabled_member_count.to_string()),
                ("total", detail.total_member_count.to_string()),
            ],
        ))
        .text_size(px(12.0))
        .text_color(theme.fg_muted)
        .into_element(),
        text(strategy_label(detail.strategy, locale))
            .text_size(px(12.0))
            .text_color(theme.fg_muted)
            .into_element(),
    ];

    let id_toggle = detail.id.clone();
    let cur_enabled = detail.enabled;
    let b_toggle = bridge.clone();
    let enabled_switch = view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(
            text(locale.tr("Enabled", "启用", "啟用"))
                .text_size(px(12.0))
                .text_color(theme.fg_secondary),
        )
        .child(toggle_switch(cur_enabled, busy, theme, move || {
            b_toggle.send(ManagementCommand::SetRouteGroupEnabled {
                route_id: id_toggle.clone(),
                enabled: !cur_enabled,
            });
        }))
        .into_element();

    let id_dup = detail.id.clone();
    let b_dup = bridge.clone();
    let dup_btn = secondary_btn(
        locale.tr("Duplicate", "复制", "複製"),
        Some(icons::copy()),
        busy,
        false,
        28.0,
        theme,
        move || {
            b_dup.send(ManagementCommand::DuplicateRouteGroup {
                route_id: id_dup.clone(),
            });
        },
    );

    let id_del = detail.id.clone();
    let name_del = detail.display_name.clone();
    let del_btn = danger_btn(
        locale.tr("Delete", "删除", "刪除"),
        Some(icons::trash()),
        false,
        busy,
        28.0,
        theme,
        move || {
            confirm_modal.set(Some(ConfirmModalState::DeleteRouteGroup {
                route_id: id_del.clone(),
                name: name_del.clone(),
            }));
        },
    );

    let header = ws_page_header(
        ws_header_icon_plate(icons::route(), theme.primary, theme),
        title_row.into_element(),
        facts,
        vec![enabled_switch, dup_btn, del_btn],
        theme,
    );

    // ── 3 Underline Tabs ─────────────────────────────────────────────────
    let tab_order = [
        RouteGroupDetailTab::Overview,
        RouteGroupDetailTab::Members,
        RouteGroupDetailTab::Settings,
    ];
    let tab_items = vec![
        UnderlineTabItem::new(locale.tr("Overview", "概览", "概覽")),
        UnderlineTabItem::new(locale.tr("Members", "成员", "成員"))
            .with_badge(detail.total_member_count.to_string()),
        UnderlineTabItem::new(locale.tr("Settings", "设置", "設定")),
    ];
    let active_idx = tab_order
        .iter()
        .position(|tab| *tab == active_tab)
        .unwrap_or(0);
    let b_tab = bridge.clone();
    let tab_bar = underline_tabs(tab_items, active_idx, theme, move |idx| {
        if let Some(tab) = tab_order.get(idx).copied() {
            b_tab.send(ManagementCommand::SetRouteGroupDetailTab { tab });
        }
    });

    // ── Active Tab Body ──────────────────────────────────────────────────
    let body = match active_tab {
        RouteGroupDetailTab::Overview => {
            render_route_group_overview(&snap, &detail, confirm_modal, theme, bridge.clone())
        }
        RouteGroupDetailTab::Members => {
            render_route_group_members_tab(&snap, &detail, local, theme, bridge.clone())
        }
        RouteGroupDetailTab::Settings => {
            render_route_group_settings_tab(&snap, &detail, local, theme, bridge.clone())
        }
    };

    view()
        .w_full()
        .h_full()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .flex_col()
        .bg(theme.canvas_bg)
        .child(
            view()
                .w_full()
                .flex_shrink_0()
                .bg(theme.canvas_bg)
                .child(centered_stage(
                    PROVIDERS_STAGE_MAX_WIDTH,
                    24.0,
                    view()
                        .w_full()
                        .pt(px(18.0))
                        .pb(px(4.0))
                        .flex_col()
                        .gap(px(12.0))
                        .child(header)
                        .child(tab_bar),
                )),
        )
        .child(
            scroll()
                .flex_1()
                .w_full()
                .min_w(px(0.0))
                .min_h(px(0.0))
                .child(centered_stage(
                    PROVIDERS_STAGE_MAX_WIDTH,
                    24.0,
                    view()
                        .w_full()
                        .min_w(px(0.0))
                        .pt(px(14.0))
                        .pb(px(32.0))
                        .flex_col()
                        .gap(px(16.0))
                        .child(body),
                )),
        )
        .into_element()
}

/// Full-pane Create Route Group authoring view.
pub fn render_create_route_group(
    snap: Arc<ManagementSnapshot>,
    local: ProvidersLocalState,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let busy = snap.providers_section.busy;
    let form = local.create_route_form;

    let header = ws_page_header(
        ws_header_icon_plate(icons::route(), theme.primary, theme),
        text(locale.tr("New route group", "新建路由组", "新增路由組"))
            .text_size(px(18.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.fg)
            .into_element(),
        vec![
            text(locale.tr(
                "Group models across Providers for failover, weighting, or low-latency routing through the local Gateway.",
                "将多个供应商的模型组合为一条路由，通过本地网关实现故障转移、权重分发或低延迟路由。",
                "將多個供應商的模型組合為一條路由，透過本機閘道實現容錯移轉、權重分發或低延遲路由。",
            ))
            .text_size(px(12.0))
            .text_color(theme.fg_muted)
            .into_element(),
        ],
        Vec::new(),
        theme,
    );

    let name_section = render_name_section(form, busy, locale, theme);
    let members_section = render_members_editor(
        form,
        &snap.providers_section.palette_providers,
        &snap.providers_section.palette_suggestions,
        local,
        busy,
        locale,
        theme,
    );
    let strategy_section = render_strategy_and_behaviour_section(form, busy, locale, theme);
    let limits_section = render_limits_section(form, busy, locale, theme);
    let visibility_section = render_visibility_section(form, busy, locale, theme);

    let err = form.error.get();
    let b_cancel = bridge.clone();
    let b_save = bridge;

    let footer = view()
        .w_full()
        .flex_shrink_0()
        .bg(theme.card_surface)
        .border_t_1()
        .border_color(theme.divider_border)
        .child(centered_stage(
            PROVIDERS_STAGE_MAX_WIDTH,
            24.0,
            view()
                .w_full()
                .py(px(12.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(view().flex_1().min_w(px(0.0)).children(err.map(|msg| {
                    text(msg)
                        .text_size(px(12.0))
                        .text_color(theme.danger)
                        .truncate()
                })))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(ghost_btn(
                            locale.tr("Cancel", "取消", "取消"),
                            None,
                            false,
                            busy,
                            30.0,
                            theme,
                            move || {
                                b_cancel.send(ManagementCommand::CancelCreateRouteGroupPage);
                            },
                        ))
                        .child(accent_cta_btn(
                            locale.tr("Create route group", "创建路由组", "建立路由組"),
                            None,
                            busy,
                            30.0,
                            theme,
                            move || {
                                submit_route_group_form(None, form, locale, &b_save);
                            },
                        )),
                ),
        ));

    view()
        .w_full()
        .h_full()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .flex_col()
        .bg(theme.canvas_bg)
        .child(
            view()
                .w_full()
                .flex_shrink_0()
                .bg(theme.canvas_bg)
                .border_b_1()
                .border_color(theme.divider_border)
                .child(centered_stage(
                    PROVIDERS_STAGE_MAX_WIDTH,
                    24.0,
                    view().w_full().pt(px(18.0)).pb(px(14.0)).child(header),
                )),
        )
        .child(
            scroll()
                .flex_1()
                .w_full()
                .min_w(px(0.0))
                .min_h(px(0.0))
                .child(centered_stage(
                    PROVIDERS_STAGE_MAX_WIDTH,
                    24.0,
                    view()
                        .w_full()
                        .min_w(px(0.0))
                        .pt(px(14.0))
                        .pb(px(28.0))
                        .flex_col()
                        .gap(px(16.0))
                        .child(name_section)
                        .child(members_section)
                        .child(strategy_section)
                        .child(limits_section)
                        .child(visibility_section),
                )),
        )
        .child(footer)
        .into_element()
}

// ── Route Group Overview Tab ─────────────────────────────────────────────────

fn render_route_group_overview(
    snap: &ManagementSnapshot,
    detail: &crate::bridge::RouteGroupDetailView,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let busy = snap.providers_section.busy;

    let bound_count = detail.agent_bindings.iter().filter(|a| a.bound).count();
    let default_count = detail
        .agent_bindings
        .iter()
        .filter(|a| a.is_default)
        .count();
    let success_caption = if detail.traffic.total == 0 {
        locale
            .tr("No traffic yet", "还没有流量", "還沒有流量")
            .to_string()
    } else {
        format!(
            "{} {:.0}%",
            locale.tr("Success", "成功率", "成功率"),
            detail.traffic.succeeded as f64 * 100.0 / detail.traffic.total as f64
        )
    };
    let fmt_ms = |v: Option<i64>| {
        v.map(|ms| format!("{ms} ms"))
            .unwrap_or_else(|| "—".to_string())
    };

    let kpis = ws_kpi_strip(
        vec![
            ws_stat_tile(
                locale.tr("Members", "成员", "成員"),
                format!(
                    "{}/{}",
                    detail.enabled_member_count, detail.total_member_count
                ),
                strategy_label(detail.strategy, locale),
                None,
                theme,
            ),
            ws_stat_tile(
                locale.tr("Requests", "请求", "請求"),
                detail.traffic.total.to_string(),
                success_caption,
                None,
                theme,
            ),
            ws_stat_tile(
                locale.tr("Latency p50", "延迟 p50", "延遲 p50"),
                fmt_ms(detail.traffic.p50_ms),
                format!("p95 {}", fmt_ms(detail.traffic.p95_ms)),
                None,
                theme,
            ),
            ws_stat_tile(
                locale.tr("Agents", "Agent", "Agent"),
                bound_count.to_string(),
                locale.tr_fmt(
                    "Default for {count}",
                    "{count} 个默认使用",
                    "{count} 個預設使用",
                    &[("count", default_count.to_string())],
                ),
                None,
                theme,
            ),
        ],
        theme,
    );

    let traffic_card = ws_traffic_card(
        &detail.traffic,
        snap.providers_section.traffic_range,
        None,
        locale,
        theme,
        bridge.clone(),
    );

    // Read-only attempt order
    let mut attempt_rows: Vec<AnyElement> = Vec::new();
    if detail.members.is_empty() {
        attempt_rows.push(
            view()
                .p(px(10.0))
                .child(
                    text(locale.tr(
                        "No members yet. Open the Members tab to add Provider models.",
                        "还没有成员，请切换到“成员”标签添加供应商模型。",
                        "還沒有成員，請切換至「成員」分頁新增供應商模型。",
                    ))
                    .text_size(px(12.0))
                    .text_color(theme.fg_muted),
                )
                .into_element(),
        );
    } else {
        for (idx, member) in detail.members.iter().enumerate() {
            let b_jump = bridge.clone();
            let pid = member.provider_id.clone();
            let mut pills = view().flex_row().items_center().gap(px(6.0));
            if detail.strategy == RouteStrategy::Weighted {
                pills = pills.child(muted_pill(format!("×{}", member.weight), true, theme));
            }
            if let Some(effort) = member.reasoning_effort {
                pills = pills.child(muted_pill(reasoning_effort_label(effort), false, theme));
            }
            if !member.enabled {
                pills = pills.child(muted_pill(
                    locale.tr("Off", "已停用", "已停用"),
                    false,
                    theme,
                ));
            } else if !member.available {
                pills = pills.child(status_pill(
                    locale.tr("Unavailable", "不可用", "不可用"),
                    theme.warning,
                    false,
                    theme,
                ));
            }
            attempt_rows.push(
                tonal_tile(theme)
                    .w_full()
                    .px(px(12.0))
                    .py(px(9.0))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(10.0))
                            .min_w(px(0.0))
                            .flex_1()
                            .child(
                                text(format!("#{}", idx + 1))
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .tabular_nums()
                                    .text_color(theme.fg_muted)
                                    .flex_shrink_0(),
                            )
                            .child(ws_bare_provider_mark(&member.provider_brand, 16.0, theme))
                            .child(
                                view()
                                    .flex_col()
                                    .gap(px(1.0))
                                    .min_w(px(0.0))
                                    .flex_1()
                                    .child(
                                        button()
                                            .on_press(move || {
                                                b_jump.send(
                                                    ManagementCommand::SelectWorkspaceProvider {
                                                        profile_id: pid.clone(),
                                                    },
                                                );
                                            })
                                            .child(
                                                text(member.provider_name.clone())
                                                    .text_size(px(12.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(theme.fg)
                                                    .truncate(),
                                            ),
                                    )
                                    .child(
                                        text(member.model_id.clone())
                                            .text_size(px(11.5))
                                            .font_family("monospace")
                                            .text_color(theme.fg_muted)
                                            .truncate(),
                                    ),
                            ),
                    )
                    .child(pills)
                    .into_element(),
            );
        }
    }

    let b_edit_members = bridge.clone();
    let attempt_section = section_card(
        Some(locale.tr("Attempt order", "尝试顺序", "嘗試順序")),
        Some(strategy_description(detail.strategy, locale)),
        Some(ghost_btn(
            locale.tr("Edit members", "编辑成员", "編輯成員"),
            None,
            false,
            busy,
            26.0,
            theme,
            move || {
                b_edit_members.send(ManagementCommand::SetRouteGroupDetailTab {
                    tab: RouteGroupDetailTab::Members,
                });
            },
        )),
        vec![
            view()
                .w_full()
                .p(px(6.0))
                .flex_col()
                .gap(px(6.0))
                .children(attempt_rows)
                .into_element(),
        ],
        theme,
    );

    // Model names chips
    let model_names_body = if detail.model_names.is_empty() {
        view()
            .p(px(10.0))
            .child(
                text(locale.tr(
                    "No model names exposed yet.",
                    "暂未对外暴露模型名称。",
                    "暫未對外暴露模型名稱。",
                ))
                .text_size(px(12.0))
                .text_color(theme.fg_muted),
            )
            .into_element()
    } else {
        view()
            .w_full()
            .p(px(8.0))
            .flex_row()
            .flex_wrap()
            .gap(px(6.0))
            .children(
                detail
                    .model_names
                    .iter()
                    .map(|name| muted_pill(name.clone(), true, theme)),
            )
            .into_element()
    };
    let model_names_section = section_card(
        Some(locale.tr("Model names", "模型名称", "模型名稱")),
        Some(locale.tr(
            "Model identifiers an Agent can request through this route group.",
            "Agent 可通过此路由组请求的模型标识。",
            "Agent 可透過此路由組請求的模型識別碼。",
        )),
        None,
        vec![model_names_body],
        theme,
    );

    let agents_section = ws_agent_bindings_section(
        true,
        detail.id.clone(),
        &detail.agent_bindings,
        busy,
        confirm_modal,
        locale,
        theme,
        bridge,
    );

    view()
        .w_full()
        .flex_col()
        .gap(px(16.0))
        .child(kpis)
        .child(traffic_card)
        .child(attempt_section)
        .child(model_names_section)
        .child(agents_section)
        .into_element()
}

// ── Route Group Members Tab ──────────────────────────────────────────────────

fn render_route_group_members_tab(
    snap: &ManagementSnapshot,
    detail: &crate::bridge::RouteGroupDetailView,
    local: ProvidersLocalState,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let busy = snap.providers_section.busy;
    let form = local.route_form;

    let editor = render_members_editor(
        form,
        &snap.providers_section.palette_providers,
        &snap.providers_section.palette_suggestions,
        local,
        busy,
        locale,
        theme,
    );

    let footer = render_edit_form_footer(detail, form, busy, locale, theme, bridge);

    view()
        .w_full()
        .flex_col()
        .gap(px(16.0))
        .child(editor)
        .child(footer)
        .into_element()
}

// ── Route Group Settings Tab ─────────────────────────────────────────────────

fn render_route_group_settings_tab(
    snap: &ManagementSnapshot,
    detail: &crate::bridge::RouteGroupDetailView,
    local: ProvidersLocalState,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let busy = snap.providers_section.busy;
    let form = local.route_form;

    let name_section = render_name_section(form, busy, locale, theme);
    let strategy_section = render_strategy_and_behaviour_section(form, busy, locale, theme);
    let limits_section = render_limits_section(form, busy, locale, theme);
    let visibility_section = render_visibility_section(form, busy, locale, theme);
    let footer = render_edit_form_footer(detail, form, busy, locale, theme, bridge);

    view()
        .w_full()
        .flex_col()
        .gap(px(16.0))
        .child(name_section)
        .child(strategy_section)
        .child(limits_section)
        .child(visibility_section)
        .child(footer)
        .into_element()
}

// ── Shared Form Sections (Used by both Detail & Create Route Group) ──────────

fn render_name_section(
    form: RouteGroupFormSignals,
    _busy: bool,
    locale: NshLocale,
    theme: NshTheme,
) -> AnyElement {
    let body = view()
        .w_full()
        .p(px(10.0))
        .flex_col()
        .gap(px(6.0))
        .child(
            text(locale.tr("Name", "名称", "名稱"))
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_secondary),
        )
        .child(text_field(
            move || form.display_name.get(),
            locale.tr(
                "e.g. Coding Primary",
                "例如：编码主力路由",
                "例如：程式設計主力路由",
            ),
            false,
            false,
            true,
            None,
            theme,
            move |v| form.display_name.set(v),
        ))
        .into_element();

    section_card(
        Some(locale.tr("Basics", "基本信息", "基本資訊")),
        None,
        None,
        vec![body],
        theme,
    )
    .into_element()
}

fn render_members_editor(
    form: RouteGroupFormSignals,
    palette_providers: &[RoutePaletteProviderView],
    palette_suggestions: &[RoutePaletteSuggestionView],
    local: ProvidersLocalState,
    busy: bool,
    locale: NshLocale,
    theme: NshTheme,
) -> AnyElement {
    let members = form.members.get();
    let count = members.len();
    let strategy = form.strategy.get();
    let full = count >= MAX_ROUTE_GROUP_MEMBERS;

    // ── Pipeline Card ────────────────────────────────────────────────────
    let mut pipeline_rows: Vec<AnyElement> = Vec::new();
    if members.is_empty() {
        pipeline_rows.push(
            view()
                .p(px(12.0))
                .child(
                    text(locale.tr(
                        "No members yet. Pick a template, a suggestion, or any Provider model below.",
                        "还没有成员。可从下方选择模板、推荐组合或任意供应商模型。",
                        "還沒有成員。可從下方選擇範本、推薦組合或任意供應商模型。",
                    ))
                    .text_size(px(12.0))
                    .text_color(theme.fg_muted),
                )
                .into_element(),
        );
    } else {
        for (idx, member) in members.iter().enumerate() {
            let can_up = idx > 0 && !busy;
            let can_down = idx + 1 < count && !busy;
            let current_weight = member.weight;
            let current_effort = member.reasoning_effort;
            let current_enabled = member.enabled;

            let move_btns = reorder_controls(
                can_up,
                can_down,
                false,
                theme,
                move || {
                    let mut list = form.members.get_untracked();
                    if idx > 0 && idx < list.len() {
                        list.swap(idx - 1, idx);
                        form.members.set(list);
                    }
                },
                move || {
                    let mut list = form.members.get_untracked();
                    if idx + 1 < list.len() {
                        list.swap(idx, idx + 1);
                        form.members.set(list);
                    }
                },
            );

            // Weight pills (shown prominently when Weighted or compactly always)
            let mut weight_row = view().flex_row().items_center().gap(px(4.0)).child(
                text(locale.tr("Weight", "权重", "權重"))
                    .text_size(px(11.0))
                    .text_color(theme.fg_muted),
            );
            for w in WEIGHT_CHOICES {
                let active = current_weight == w;
                weight_row = weight_row.child(
                    button()
                        .disabled(busy)
                        .on_press(move || {
                            let mut list = form.members.get_untracked();
                            if let Some(m) = list.get_mut(idx) {
                                m.weight = w;
                                form.members.set(list);
                            }
                        })
                        .px(px(7.0))
                        .h(px(22.0))
                        .rounded(px(6.0))
                        .bg(if active {
                            theme.tinted_surface(theme.primary)
                        } else {
                            theme.surface_card
                        })
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .child(
                            text(w.to_string())
                                .text_size(px(11.0))
                                .font_weight(if active {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::NORMAL
                                })
                                .tabular_nums()
                                .text_color(if active {
                                    theme.primary
                                } else {
                                    theme.fg_secondary
                                }),
                        ),
                );
            }

            // Reasoning effort pills: Inherit + ProviderReasoningEffortLevel::ALL
            let mut effort_row = view()
                .flex_row()
                .items_center()
                .flex_wrap()
                .gap(px(4.0))
                .child(
                    text(locale.tr("Effort", "推理深度", "推理深度"))
                        .text_size(px(11.0))
                        .text_color(theme.fg_muted),
                );
            let inherit_active = current_effort.is_none();
            effort_row = effort_row.child(
                button()
                    .disabled(busy)
                    .on_press(move || {
                        let mut list = form.members.get_untracked();
                        if let Some(m) = list.get_mut(idx) {
                            m.reasoning_effort = None;
                            form.members.set(list);
                        }
                    })
                    .px(px(7.0))
                    .h(px(22.0))
                    .rounded(px(6.0))
                    .bg(if inherit_active {
                        theme.tinted_surface(theme.primary)
                    } else {
                        theme.surface_card
                    })
                    .flex_row()
                    .items_center()
                    .child(
                        text(locale.tr("Inherit", "跟随默认", "跟隨預設"))
                            .text_size(px(11.0))
                            .text_color(if inherit_active {
                                theme.primary
                            } else {
                                theme.fg_secondary
                            }),
                    ),
            );
            for level in ProviderReasoningEffortLevel::ALL {
                let active = current_effort == Some(level);
                effort_row = effort_row.child(
                    button()
                        .disabled(busy)
                        .on_press(move || {
                            let mut list = form.members.get_untracked();
                            if let Some(m) = list.get_mut(idx) {
                                m.reasoning_effort = Some(level);
                                form.members.set(list);
                            }
                        })
                        .px(px(7.0))
                        .h(px(22.0))
                        .rounded(px(6.0))
                        .bg(if active {
                            theme.tinted_surface(theme.primary)
                        } else {
                            theme.surface_card
                        })
                        .flex_row()
                        .items_center()
                        .child(
                            text(reasoning_effort_label(level))
                                .text_size(px(11.0))
                                .text_color(if active {
                                    theme.primary
                                } else {
                                    theme.fg_secondary
                                }),
                        ),
                );
            }

            let top_line = view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .min_w(px(0.0))
                        .flex_1()
                        .child(
                            text(format!("#{}", idx + 1))
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .tabular_nums()
                                .text_color(theme.fg_muted),
                        )
                        .child(move_btns)
                        .child(ws_bare_provider_mark(&member.provider_brand, 16.0, theme))
                        .child(
                            view()
                                .flex_col()
                                .min_w(px(0.0))
                                .flex_1()
                                .overflow_hidden()
                                .child(
                                    text(member.provider_name.clone())
                                        .w_full()
                                        .min_w(px(0.0))
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.fg)
                                        .truncate(),
                                )
                                .child(
                                    text(member.model_id.clone())
                                        .w_full()
                                        .min_w(px(0.0))
                                        .text_size(px(11.5))
                                        .font_family("monospace")
                                        .text_color(theme.fg_muted)
                                        .truncate(),
                                ),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .flex_shrink_0()
                        .child(toggle_switch(current_enabled, busy, theme, move || {
                            let mut list = form.members.get_untracked();
                            if let Some(m) = list.get_mut(idx) {
                                m.enabled = !current_enabled;
                                form.members.set(list);
                            }
                        }))
                        .child(icon_btn(
                            icons::x_mark(),
                            24.0,
                            12.0,
                            theme.fg_muted,
                            busy,
                            theme,
                            move || {
                                let mut list = form.members.get_untracked();
                                if idx < list.len() {
                                    list.remove(idx);
                                    form.members.set(list);
                                }
                            },
                        )),
                );

            let controls_line = view()
                .w_full()
                .flex_row()
                .items_center()
                .flex_wrap()
                .gap(px(14.0))
                .pl(px(28.0))
                .when(strategy == RouteStrategy::Weighted, |el| {
                    el.child(weight_row)
                })
                .child(effort_row);

            pipeline_rows.push(
                tonal_tile(theme)
                    .w_full()
                    .px(px(12.0))
                    .py(px(10.0))
                    .flex_col()
                    .gap(px(8.0))
                    .child(top_line)
                    .child(controls_line)
                    .into_element(),
            );
        }
    }

    let pipeline_card = section_card(
        Some(locale.tr("Pipeline", "成员顺序", "成員順序")),
        Some(locale.tr(
            "Up to 16 Provider models. Reorder to set failover priority or tune per-member effort.",
            "最多 16 个供应商模型；调整顺序即可设置故障转移优先级，或按成员覆盖推理深度。",
            "最多 16 個供應商模型；調整順序即可設定容錯移轉優先順序，或按成員覆寫推理深度。",
        )),
        Some(muted_pill(format!("{count}/{MAX_ROUTE_GROUP_MEMBERS}"), true, theme).into_element()),
        vec![
            view()
                .w_full()
                .p(px(6.0))
                .flex_col()
                .gap(px(6.0))
                .children(pipeline_rows)
                .into_element(),
        ],
        theme,
    );

    // ── Add Models Palette Card ──────────────────────────────────────────
    let palette_card = render_add_models_palette(
        form,
        palette_providers,
        palette_suggestions,
        local,
        busy,
        full,
        locale,
        theme,
    );

    view()
        .w_full()
        .flex_col()
        .gap(px(14.0))
        .child(pipeline_card)
        .child(palette_card)
        .into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_add_models_palette(
    form: RouteGroupFormSignals,
    palette_providers: &[RoutePaletteProviderView],
    palette_suggestions: &[RoutePaletteSuggestionView],
    local: ProvidersLocalState,
    busy: bool,
    full: bool,
    locale: NshLocale,
    theme: NshTheme,
) -> AnyElement {
    let current_members = form.members.get();

    // 1. One-click templates
    let templates = [
        (
            RouteTemplateKind::Stable,
            locale.tr("Stable", "稳妥主力", "穩妥主力"),
            locale.tr(
                "Top flagship models ordered for automatic failover",
                "按顺序编排主力旗舰模型用于自动故障转移",
                "依序編排主力旗艦模型用於自動容錯移轉",
            ),
        ),
        (
            RouteTemplateKind::Lightweight,
            locale.tr("Lightweight", "轻量高速", "輕量高速"),
            locale.tr(
                "Fast, smaller models across Providers",
                "汇集各供应商的轻量高速模型",
                "匯集各供應商的輕量高速模型",
            ),
        ),
        (
            RouteTemplateKind::LowLatency,
            locale.tr("Low latency", "最低延迟", "最低延遲"),
            locale.tr(
                "Uses Lowest latency strategy across available models",
                "使用最低延迟策略在可用模型间调度",
                "使用最低延遲策略在可用模型間排程",
            ),
        ),
        (
            RouteTemplateKind::SameModel,
            locale.tr("Same model", "同模型多源", "同模型多源"),
            locale.tr(
                "Same model backed by multiple Providers",
                "同一模型由多个供应商互为热备",
                "同一模型由多個供應商互為熱備",
            ),
        ),
    ];

    let providers_arc: Arc<[RoutePaletteProviderView]> = palette_providers.to_vec().into();
    let suggestions_arc: Arc<[RoutePaletteSuggestionView]> = palette_suggestions.to_vec().into();

    let mut template_bar = view().w_full().flex_row().flex_wrap().gap(px(6.0));
    for (kind, label, tip) in templates {
        let provs = providers_arc.clone();
        let suggs = suggestions_arc.clone();
        template_bar = template_bar.child(view().tooltip(tonal_tooltip(tip, theme)).child(
            secondary_btn(
                label,
                Some(icons::sparkles()),
                busy || palette_providers.is_empty(),
                true,
                26.0,
                theme,
                move || {
                    apply_route_template(kind, form, &provs, &suggs);
                },
            ),
        ));
    }

    // 2. Suggested multi-provider models (top 3)
    let mut suggested_strip = view().w_full().flex_col().gap(px(6.0));
    if !palette_suggestions.is_empty() {
        let mut chips = view().w_full().flex_row().flex_wrap().gap(px(6.0));
        for sugg in palette_suggestions.iter().take(3) {
            let provs = providers_arc.clone();
            let model_id = sugg.model_id.clone();
            let provider_ids = sugg.provider_ids.clone();
            let label = format!("{} ({})", sugg.model_id, sugg.provider_names.join(" · "));
            chips = chips.child(
                button()
                    .disabled(busy || full)
                    .on_press(move || {
                        add_suggestion_members(form, &model_id, &provider_ids, &provs);
                    })
                    .px(px(10.0))
                    .h(px(26.0))
                    .rounded(px(7.0))
                    .bg(theme.tinted_surface(theme.primary))
                    .hover(|s| s.bg(with_alpha(theme.primary, 0.22)))
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .child(svg(icons::plus()).size(px(12.0)).text_color(theme.primary))
                    .child(
                        text(label)
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.primary)
                            .truncate(),
                    ),
            );
        }
        suggested_strip = suggested_strip
            .child(
                text(locale.tr(
                    "Suggested multi-provider models",
                    "推荐的多供应商同款模型",
                    "推薦的多供應商同款模型",
                ))
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_muted),
            )
            .child(chips);
    }

    // 3. Search + foldable per-Provider models
    let query = local.palette_search.get().trim().to_lowercase();
    let expanded = local.palette_expanded_providers.get();

    let mut provider_rows: Vec<AnyElement> = Vec::new();
    for prov in palette_providers {
        let filtered_models: Vec<&String> = prov
            .models
            .iter()
            .filter(|m| {
                query.is_empty()
                    || m.to_lowercase().contains(&query)
                    || prov.provider_name.to_lowercase().contains(&query)
            })
            .collect();
        if filtered_models.is_empty() {
            continue;
        }
        let is_open = !query.is_empty() || expanded.contains(&prov.provider_id);
        let pid_toggle = prov.provider_id.clone();

        let head = button()
            .w_full()
            .px(px(10.0))
            .py(px(7.0))
            .rounded(px(8.0))
            .bg(theme.surface_elevated)
            .hover(|s| s.bg(theme.surface_hover))
            .on_press(move || {
                let mut set = local.palette_expanded_providers.get_untracked();
                if !set.remove(&pid_toggle) {
                    set.insert(pid_toggle.clone());
                }
                local.palette_expanded_providers.set(set);
            })
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .min_w(px(0.0))
                    .flex_1()
                    .child(
                        svg(if is_open {
                            icons::chevron_down()
                        } else {
                            icons::chevron_right()
                        })
                        .size(px(13.0))
                        .text_color(theme.fg_muted),
                    )
                    .child(ws_bare_provider_mark(&prov.provider_brand, 16.0, theme))
                    .child(
                        text(prov.provider_name.clone())
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg)
                            .truncate(),
                    ),
            )
            .child(muted_pill(filtered_models.len().to_string(), true, theme));

        let mut block = view().w_full().flex_col().gap(px(6.0)).child(head);
        if is_open {
            let mut pills = view()
                .w_full()
                .pl(px(22.0))
                .pb(px(4.0))
                .flex_row()
                .flex_wrap()
                .gap(px(6.0));
            for model_id in filtered_models {
                let already = current_members
                    .iter()
                    .any(|m| m.provider_id == prov.provider_id && m.model_id == *model_id);
                let pid = prov.provider_id.clone();
                let pname = prov.provider_name.clone();
                let pbrand = prov.provider_brand.clone();
                let mid = model_id.clone();
                let p_enabled = prov.enabled;

                pills = pills.child(
                    button()
                        .disabled(busy || (!already && full))
                        .on_press(move || {
                            let mut list = form.members.get_untracked();
                            if let Some(pos) = list
                                .iter()
                                .position(|m| m.provider_id == pid && m.model_id == mid)
                            {
                                list.remove(pos);
                            } else if list.len() < MAX_ROUTE_GROUP_MEMBERS {
                                list.push(RouteGroupMemberView {
                                    provider_id: pid.clone(),
                                    provider_name: pname.clone(),
                                    provider_brand: pbrand.clone(),
                                    model_id: mid.clone(),
                                    weight: 1,
                                    reasoning_effort: None,
                                    enabled: true,
                                    available: p_enabled,
                                });
                            }
                            form.members.set(list);
                        })
                        .px(px(9.0))
                        .h(px(25.0))
                        .rounded(px(6.0))
                        .bg(if already {
                            theme.tinted_surface(theme.primary)
                        } else {
                            theme.surface_card
                        })
                        .hover(|s| {
                            s.bg(if already {
                                with_alpha(theme.primary, 0.22)
                            } else {
                                theme.surface_hover
                            })
                        })
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .when(already, |el| {
                            el.child(svg(icons::check()).size(px(12.0)).text_color(theme.primary))
                        })
                        .child(
                            text(model_id.clone())
                                .text_size(px(11.5))
                                .font_family("monospace")
                                .text_color(if already { theme.primary } else { theme.fg }),
                        ),
                );
            }
            block = block.child(pills);
        }
        provider_rows.push(block.into_element());
    }

    if provider_rows.is_empty() {
        provider_rows.push(
            text(locale.tr(
                "No Provider models match your filter.",
                "没有匹配筛选条件的供应商模型。",
                "沒有符合篩選條件的供應商模型。",
            ))
            .text_size(px(12.0))
            .text_color(theme.fg_muted)
            .into_element(),
        );
    }

    let body = view()
        .w_full()
        .p(px(10.0))
        .flex_col()
        .gap(px(12.0))
        .child(
            view()
                .w_full()
                .flex_col()
                .gap(px(6.0))
                .child(
                    text(locale.tr("Quick templates", "快捷模板", "快速範本"))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_muted),
                )
                .child(template_bar),
        )
        .when(!palette_suggestions.is_empty(), |el| {
            el.child(suggested_strip)
        })
        .child(search_bar(
            local.palette_search,
            locale.tr(
                "Filter Providers or models",
                "搜索供应商或模型",
                "搜尋供應商或模型",
            ),
            true,
            30.0,
            theme,
            |_| {},
        ))
        .child(
            view()
                .w_full()
                .flex_col()
                .gap(px(6.0))
                .children(provider_rows),
        )
        .into_element();

    section_card(
        Some(locale.tr("Add models", "添加模型", "新增模型")),
        Some(locale.tr(
            "Click any model below to add or remove it from the pipeline.",
            "点击下方任意模型即可将其加入或移出成员顺序。",
            "點擊下方任意模型即可將其加入或移出成員順序。",
        )),
        None,
        vec![body],
        theme,
    )
    .into_element()
}

fn render_strategy_and_behaviour_section(
    form: RouteGroupFormSignals,
    busy: bool,
    locale: NshLocale,
    theme: NshTheme,
) -> AnyElement {
    let active_strategy = form.strategy.get();

    let mut strategy_grid = view().w_full().flex_row().flex_wrap().gap(px(8.0));
    for s in RouteStrategy::ALL {
        let selected = active_strategy == s;
        strategy_grid = strategy_grid.child(
            button()
                .flex_1()
                .min_w(px(180.0))
                .disabled(busy)
                .on_press(move || {
                    form.strategy.set(s);
                })
                .p(px(11.0))
                .rounded(px(9.0))
                .bg(if selected {
                    theme.tinted_surface(theme.primary)
                } else {
                    theme.surface_elevated
                })
                .hover(|st| {
                    st.bg(if selected {
                        with_alpha(theme.primary, 0.22)
                    } else {
                        theme.surface_hover
                    })
                })
                .flex_col()
                .items_start()
                .gap(px(3.0))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            text(strategy_label(s, locale))
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if selected { theme.primary } else { theme.fg }),
                        )
                        .when(selected, |el| {
                            el.child(svg(icons::check()).size(px(14.0)).text_color(theme.primary))
                        }),
                )
                .child(
                    text(strategy_description(s, locale))
                        .text_size(px(11.5))
                        .text_color(theme.fg_muted),
                ),
        );
    }

    let pin_row = setting_toggle_row(
        locale.tr("Pin session", "会话粘性", "工作階段黏性"),
        locale.tr(
            "Keep follow-up turns in the same conversation on the member that answered first.",
            "同一会话的后续请求尽量保持在首次响应的成员上。",
            "同一工作階段的後續請求盡量保持在首次回應的成員上。",
        ),
        form.pin_session.get(),
        busy,
        theme,
        move |v| form.pin_session.set(v),
    );

    let failover_row = setting_toggle_row(
        locale.tr("Auto-failover", "自动故障转移", "自動容錯移轉"),
        locale.tr(
            "When a member fails or hits rate limits, automatically try the next member.",
            "当某个成员出错或触发限流时，自动尝试下一个成员。",
            "當某個成員出錯或觸發限流時，自動嘗試下一個成員。",
        ),
        form.auto_failover.get(),
        busy,
        theme,
        move |v| form.auto_failover.set(v),
    );

    section_card(
        Some(locale.tr("Strategy", "调度策略", "排程策略")),
        None,
        None,
        vec![
            view()
                .w_full()
                .p(px(10.0))
                .flex_col()
                .gap(px(12.0))
                .child(strategy_grid)
                .child(pin_row)
                .child(failover_row)
                .into_element(),
        ],
        theme,
    )
    .into_element()
}

fn render_limits_section(
    form: RouteGroupFormSignals,
    busy: bool,
    locale: NshLocale,
    theme: NshTheme,
) -> AnyElement {
    let active_win = form.token_limit_window.get();
    let win_idx = GatewayTokenWindow::ALL
        .iter()
        .position(|w| *w == active_win)
        .unwrap_or(0);

    let window_control = segmented_control(
        GatewayTokenWindow::ALL
            .iter()
            .map(|w| SegmentItem::text(token_window_label(*w, locale)))
            .collect(),
        win_idx,
        true,
        30.0,
        busy,
        theme,
        move |idx| {
            if let Some(w) = GatewayTokenWindow::ALL.get(idx).copied() {
                form.token_limit_window.set(w);
            }
        },
    );

    let grid = view()
        .w_full()
        .p(px(10.0))
        .flex_col()
        .gap(px(12.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .gap(px(12.0))
                .child(labeled_numeric_field(
                    locale.tr("First token timeout (ms)", "首字超时 (ms)", "首字逾時 (ms)"),
                    form.first_token_timeout_ms,
                    "15000",
                    busy,
                    theme,
                ))
                .child(labeled_numeric_field(
                    locale.tr("Patience (ms)", "耐心等待 (ms)", "耐心等待 (ms)"),
                    form.patience_ms,
                    "4000",
                    busy,
                    theme,
                ))
                .child(labeled_numeric_field(
                    locale.tr("Context tokens", "上下文 Token 上限", "上下文 Token 上限"),
                    form.context_tokens,
                    "128000",
                    busy,
                    theme,
                )),
        )
        .child(
            view()
                .w_full()
                .flex_col()
                .gap(px(6.0))
                .child(
                    text(locale.tr(
                        "Token ceiling (local)",
                        "本地 Token 上限",
                        "本機 Token 上限",
                    ))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg_secondary),
                )
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .flex_wrap()
                        .gap(px(8.0))
                        .child(view().w(px(180.0)).child(text_field(
                            move || form.token_limit_amount.get(),
                            locale.tr(
                                "Tokens (empty = unlimited)",
                                "Token 数（留空不限）",
                                "Token 數（留空不限）",
                            ),
                            false,
                            false,
                            true,
                            None,
                            theme,
                            move |v| form.token_limit_amount.set(v),
                        )))
                        .child(window_control),
                ),
        )
        .into_element();

    section_card(
        Some(locale.tr("Limits", "超时与上限", "逾時與上限")),
        Some(locale.tr(
            "Local guardrails counted from tokens observed by the Gateway. Empty leaves a limit unset.",
            "基于网关本地观测 Token 计数的保护限制，留空表示不限制。",
            "基於閘道本機觀測 Token 計數的保護限制，留空表示不限制。",
        )),
        None,
        vec![grid],
        theme,
    )
    .into_element()
}

fn render_visibility_section(
    form: RouteGroupFormSignals,
    busy: bool,
    locale: NshLocale,
    theme: NshTheme,
) -> AnyElement {
    let hide_row = setting_toggle_row(
        locale.tr("Hide from pickers", "在选择器中隐藏", "在選擇器中隱藏"),
        locale.tr(
            "Keep this route group callable by name without listing it in Agent model pickers.",
            "仍可按名称调用该路由组，但不在 Agent 模型选择器中显示。",
            "仍可按名稱呼叫該路由組，但不在 Agent 模型選擇器中顯示。",
        ),
        form.hidden.get(),
        busy,
        theme,
        move |v| form.hidden.set(v),
    );

    let sink_row = setting_toggle_row(
        locale.tr("Use as a sink", "设为兜底路由", "設為兜底路由"),
        locale.tr(
            "Accept unmatched model names sent to this route group instead of rejecting them.",
            "接收发送到该路由组的未匹配模型名，而不是直接拒绝。",
            "接收傳送到該路由組的未符合模型名，而不是直接拒絕。",
        ),
        form.use_as_sink.get(),
        busy,
        theme,
        move |v| form.use_as_sink.set(v),
    );

    section_card(
        Some(locale.tr("Visibility", "可见性", "可見性")),
        None,
        None,
        vec![
            view()
                .w_full()
                .p(px(10.0))
                .flex_col()
                .gap(px(10.0))
                .child(hide_row)
                .child(sink_row)
                .into_element(),
        ],
        theme,
    )
    .into_element()
}

fn render_edit_form_footer(
    detail: &crate::bridge::RouteGroupDetailView,
    form: RouteGroupFormSignals,
    busy: bool,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let err = form.error.get();
    let seed = detail.form_seed.clone();
    let editing_id = detail.id.clone();

    tonal_card(theme)
        .w_full()
        .px(px(14.0))
        .py(px(10.0))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(view().flex_1().min_w(px(0.0)).children(err.map(|msg| {
            text(msg)
                .text_size(px(12.0))
                .text_color(theme.danger)
                .truncate()
        })))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(ghost_btn(
                    locale.tr("Discard changes", "放弃修改", "放棄修改"),
                    None,
                    false,
                    busy,
                    28.0,
                    theme,
                    move || {
                        form.load_seed(&seed);
                    },
                ))
                .child(primary_btn(
                    locale.tr("Save", "保存", "儲存"),
                    None,
                    busy,
                    28.0,
                    theme,
                    move || {
                        submit_route_group_form(Some(editing_id.clone()), form, locale, &bridge);
                    },
                )),
        )
        .into_element()
}

fn setting_toggle_row(
    title: &'static str,
    subtitle: &'static str,
    checked: bool,
    disabled: bool,
    theme: NshTheme,
    on_change: impl Fn(bool) + 'static,
) -> AnyElement {
    tonal_tile(theme)
        .w_full()
        .px(px(12.0))
        .py(px(9.0))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            view()
                .flex_col()
                .gap(px(2.0))
                .min_w(px(0.0))
                .flex_1()
                .child(
                    text(title)
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg),
                )
                .child(
                    text(subtitle)
                        .text_size(px(11.5))
                        .text_color(theme.fg_muted),
                ),
        )
        .child(toggle_switch(checked, disabled, theme, move || {
            on_change(!checked);
        }))
        .into_element()
}

fn labeled_numeric_field(
    label: &'static str,
    sig: Signal<String>,
    placeholder: &'static str,
    _disabled: bool,
    theme: NshTheme,
) -> AnyElement {
    view()
        .flex_1()
        .min_w(px(160.0))
        .flex_col()
        .gap(px(5.0))
        .child(
            text(label)
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_secondary),
        )
        .child(text_field(
            move || sig.get(),
            placeholder,
            false,
            false,
            true,
            None,
            theme,
            move |v| sig.set(v),
        ))
        .into_element()
}

fn submit_route_group_form(
    editing_id: Option<String>,
    form: RouteGroupFormSignals,
    locale: NshLocale,
    bridge: &Arc<ManagementBridge>,
) {
    let display_name = form.display_name.get_untracked().trim().to_string();
    if display_name.is_empty() {
        form.error.set(Some(
            locale
                .tr(
                    "Enter a name for this route group.",
                    "请为该路由组输入名称。",
                    "請為該路由組輸入名稱。",
                )
                .to_string(),
        ));
        return;
    }
    let members = form.members.get_untracked();
    if members.is_empty() {
        form.error.set(Some(
            locale
                .tr(
                    "Add at least one Provider model to this route group.",
                    "请至少添加一个供应商模型到该路由组。",
                    "請至少新增一個供應商模型到此路由組。",
                )
                .to_string(),
        ));
        return;
    }

    form.error.set(None);
    bridge.send(ManagementCommand::SaveRouteGroupForm(
        RouteGroupFormSubmit {
            editing_id,
            display_name,
            strategy: form.strategy.get_untracked(),
            pin_session: form.pin_session.get_untracked(),
            auto_failover: form.auto_failover.get_untracked(),
            first_token_timeout_ms: form.first_token_timeout_ms.get_untracked(),
            patience_ms: form.patience_ms.get_untracked(),
            context_tokens: form.context_tokens.get_untracked(),
            token_limit_amount: form.token_limit_amount.get_untracked(),
            token_limit_window: form.token_limit_window.get_untracked(),
            hidden: form.hidden.get_untracked(),
            use_as_sink: form.use_as_sink.get_untracked(),
            members: members
                .into_iter()
                .map(|m| RouteGroupMemberSubmit {
                    provider_id: m.provider_id,
                    model_id: m.model_id,
                    weight: m.weight.max(1),
                    reasoning_effort: m.reasoning_effort,
                    enabled: m.enabled,
                })
                .collect(),
        },
    ));
}

pub(crate) fn add_suggestion_members(
    form: RouteGroupFormSignals,
    model_id: &str,
    provider_ids: &[String],
    providers: &[RoutePaletteProviderView],
) {
    let mut list = form.members.get_untracked();
    for pid in provider_ids {
        if list.len() >= MAX_ROUTE_GROUP_MEMBERS {
            break;
        }
        if list
            .iter()
            .any(|m| m.provider_id == *pid && m.model_id == model_id)
        {
            continue;
        }
        if let Some(prov) = providers.iter().find(|p| p.provider_id == *pid) {
            list.push(RouteGroupMemberView {
                provider_id: prov.provider_id.clone(),
                provider_name: prov.provider_name.clone(),
                provider_brand: prov.provider_brand.clone(),
                model_id: model_id.to_string(),
                weight: 1,
                reasoning_effort: None,
                enabled: true,
                available: prov.enabled,
            });
        }
    }
    form.members.set(list);
}

pub(crate) fn apply_route_template(
    kind: RouteTemplateKind,
    form: RouteGroupFormSignals,
    providers: &[RoutePaletteProviderView],
    suggestions: &[RoutePaletteSuggestionView],
) {
    let mut picked: Vec<RouteGroupMemberView> = Vec::new();
    match kind {
        RouteTemplateKind::SameModel => {
            if let Some(first) = suggestions.first() {
                for pid in &first.provider_ids {
                    if picked.len() >= MAX_ROUTE_GROUP_MEMBERS {
                        break;
                    }
                    if let Some(prov) = providers.iter().find(|p| &p.provider_id == pid) {
                        picked.push(RouteGroupMemberView {
                            provider_id: prov.provider_id.clone(),
                            provider_name: prov.provider_name.clone(),
                            provider_brand: prov.provider_brand.clone(),
                            model_id: first.model_id.clone(),
                            weight: 1,
                            reasoning_effort: None,
                            enabled: true,
                            available: prov.enabled,
                        });
                    }
                }
            }
            form.strategy.set(RouteStrategy::Ordered);
        }
        RouteTemplateKind::Lightweight => {
            for prov in providers.iter().filter(|p| p.enabled) {
                if picked.len() >= 4 {
                    break;
                }
                let chosen = prov
                    .models
                    .iter()
                    .find(|m| {
                        let low = m.to_lowercase();
                        low.contains("mini")
                            || low.contains("flash")
                            || low.contains("haiku")
                            || low.contains("small")
                            || low.contains("nano")
                    })
                    .or_else(|| prov.models.first());
                if let Some(mid) = chosen {
                    picked.push(RouteGroupMemberView {
                        provider_id: prov.provider_id.clone(),
                        provider_name: prov.provider_name.clone(),
                        provider_brand: prov.provider_brand.clone(),
                        model_id: mid.clone(),
                        weight: 1,
                        reasoning_effort: None,
                        enabled: true,
                        available: prov.enabled,
                    });
                }
            }
            form.strategy.set(RouteStrategy::Ordered);
        }
        RouteTemplateKind::LowLatency | RouteTemplateKind::Stable => {
            for prov in providers.iter().filter(|p| p.enabled) {
                if picked.len() >= 4 {
                    break;
                }
                if let Some(mid) = prov.models.first() {
                    picked.push(RouteGroupMemberView {
                        provider_id: prov.provider_id.clone(),
                        provider_name: prov.provider_name.clone(),
                        provider_brand: prov.provider_brand.clone(),
                        model_id: mid.clone(),
                        weight: 1,
                        reasoning_effort: None,
                        enabled: true,
                        available: prov.enabled,
                    });
                }
            }
            form.strategy.set(if kind == RouteTemplateKind::LowLatency {
                RouteStrategy::LowestLatency
            } else {
                RouteStrategy::Ordered
            });
        }
    }
    if !picked.is_empty() {
        form.members.set(picked);
    }
}
