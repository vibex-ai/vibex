//! Model Gateway detail workbench (Overview, Routing, Keys, Settings).
//!
//! Three-tier surface hierarchy with 1px soft hairlines inside a 1160px
//! centered detail stage — strictly zero price/cost/quota or remaining-%
//! displays. High-frequency routing events come from `snap.gateway_live`
//! independently from `snap.providers_section`.

use std::sync::Arc;

use nsh_base::button;
use nsh_core::prelude::*;
use vibex_core::{GatewayKeyState, GatewayTokenWindow, GatewayUserAgentMode};
use vibex_nsh_ui::{
    NshLocale, NshTheme, SegmentItem, UnderlineTabItem, centered_stage, ghost_btn, icon_btn, icons,
    muted_pill, primary_btn, secondary_btn, secret_field, section_card, segmented_control,
    status_pill, text_field, toggle_switch, tonal_card, tonal_tile, underline_tabs, with_alpha,
};

use crate::{
    bridge::{
        GatewayDetailTab, GatewaySettingsSubmit, ManagementBridge, ManagementCommand,
        ManagementSnapshot, ProviderDetailTab, RankedTrafficRowView, format_compact_tokens,
    },
    overlays::ConfirmModalState,
    providers::{
        ProvidersLocalState, health_tone_color, routes_table::render_gateway_routing_tab,
        token_window_label, ws_bare_provider_mark, ws_header_icon_plate, ws_kpi_strip,
        ws_page_header, ws_stat_tile, ws_traffic_card,
    },
    shared::PROVIDERS_STAGE_MAX_WIDTH,
};

/// Render the Model Gateway detail page (4 tabs: Overview / Routing / Keys / Settings).
pub fn render_gateway_detail(
    snap: Arc<ManagementSnapshot>,
    local: ProvidersLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let busy = snap.providers_section.busy;
    let gw = &snap.providers_section.gateway_detail;
    let active_tab = snap.providers_section.gateway_tab;

    // ── Sticky Identity Header ───────────────────────────────────────────
    let is_renaming = local.gateway_renaming.get();
    let title_el: AnyElement = if is_renaming {
        let b_save = bridge.clone();
        view()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(text_field(
                move || local.gateway_rename_draft.get(),
                locale.tr("Gateway name", "网关名称", "閘道名稱"),
                false,
                false,
                true,
                Some(240.0),
                theme,
                move |v| local.gateway_rename_draft.set(v),
            ))
            .child(primary_btn(
                locale.tr("Save", "保存", "儲存"),
                None,
                busy,
                28.0,
                theme,
                move || {
                    let next = local
                        .gateway_rename_draft
                        .get_untracked()
                        .trim()
                        .to_string();
                    if !next.is_empty() {
                        b_save.send(ManagementCommand::RenameGateway { display_name: next });
                    }
                    local.gateway_renaming.set(false);
                },
            ))
            .child(ghost_btn(
                locale.tr("Cancel", "取消", "取消"),
                None,
                false,
                false,
                28.0,
                theme,
                move || local.gateway_renaming.set(false),
            ))
            .into_element()
    } else {
        text(gw.display_name.clone())
            .text_size(px(18.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.fg)
            .truncate()
            .into_element()
    };

    let state_color = health_tone_color(gw.state_tone, theme);
    let mut facts =
        vec![status_pill(gw.state_label.clone(), state_color, true, theme).into_element()];
    if let Some(addr) = gw.base_url.clone() {
        facts.push(
            text(addr)
                .text_size(px(12.0))
                .font_family("monospace")
                .text_color(theme.fg_muted)
                .into_element(),
        );
    } else {
        facts.push(
            text(locale.tr("Not listening", "未监听", "未監聽"))
                .text_size(px(12.0))
                .text_color(theme.fg_muted)
                .into_element(),
        );
    }

    let gw_enabled = gw.enabled;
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
        .child(toggle_switch(gw_enabled, busy, theme, move || {
            if gw_enabled {
                confirm_modal.set(Some(ConfirmModalState::DisableGateway));
            } else {
                b_toggle.send(ManagementCommand::SetGatewayEnabled { enabled: true });
            }
        }))
        .into_element();

    let current_name = gw.display_name.clone();
    let rename_btn = ghost_btn(
        locale.tr("Rename", "重命名", "重新命名"),
        Some(icons::pencil()),
        is_renaming,
        busy,
        28.0,
        theme,
        move || {
            local.gateway_rename_draft.set(current_name.clone());
            local.gateway_renaming.set(true);
        },
    );

    let b_copy = bridge.clone();
    let addr_copy = gw.base_url.clone();
    let copy_notice = locale
        .tr("Gateway address copied", "已复制网关地址", "已複製閘道位址")
        .to_string();
    let copy_btn = secondary_btn(
        locale.tr("Copy address", "复制地址", "複製位址"),
        Some(icons::copy()),
        addr_copy.is_none(),
        false,
        28.0,
        theme,
        move || {
            if let Some(addr) = addr_copy.clone() {
                b_copy.send(ManagementCommand::CopyToClipboard {
                    text: addr,
                    notice: copy_notice.clone(),
                });
            }
        },
    );

    let header = ws_page_header(
        ws_header_icon_plate(icons::server(), theme.primary, theme),
        title_el,
        facts,
        vec![enabled_switch, rename_btn, copy_btn],
        theme,
    );

    // ── 4 Underline Tabs ─────────────────────────────────────────────────
    let tabs = [
        (
            GatewayDetailTab::Overview,
            UnderlineTabItem::new(locale.tr("Overview", "概览", "概覽")),
        ),
        (
            GatewayDetailTab::Routing,
            UnderlineTabItem::new(locale.tr("Routing", "路由", "路由")),
        ),
        (
            GatewayDetailTab::Keys,
            UnderlineTabItem::new(locale.tr("Keys", "Key", "Key"))
                .with_badge(format!("{}/{}", gw.ready_keys, gw.total_keys)),
        ),
        (
            GatewayDetailTab::Settings,
            UnderlineTabItem::new(locale.tr("Settings", "设置", "設定")),
        ),
    ];
    let active_idx = tabs
        .iter()
        .position(|(tab, _)| *tab == active_tab)
        .unwrap_or(0);
    let tab_order: [GatewayDetailTab; 4] = [
        GatewayDetailTab::Overview,
        GatewayDetailTab::Routing,
        GatewayDetailTab::Keys,
        GatewayDetailTab::Settings,
    ];
    let b_tab = bridge.clone();
    let tab_bar = underline_tabs(
        tabs.into_iter().map(|(_, item)| item).collect(),
        active_idx,
        theme,
        move |idx| {
            if let Some(tab) = tab_order.get(idx).copied() {
                b_tab.send(ManagementCommand::SetGatewayDetailTab { tab });
            }
        },
    );

    let body = match active_tab {
        GatewayDetailTab::Overview => render_gateway_overview(&snap, theme, bridge.clone()),
        GatewayDetailTab::Routing => {
            render_gateway_routing_tab(&snap, local, confirm_modal, theme, bridge.clone())
        }
        GatewayDetailTab::Keys => {
            render_gateway_keys_tab(&snap, local, confirm_modal, theme, bridge.clone())
        }
        GatewayDetailTab::Settings => {
            render_gateway_settings_tab(&snap, local, confirm_modal, theme, bridge.clone())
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

// ── Gateway Overview Tab ─────────────────────────────────────────────────────

fn render_gateway_overview(
    snap: &ManagementSnapshot,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let gw = &snap.providers_section.gateway_detail;
    let inflight = snap.gateway_live.inflight_count;
    let state_color = health_tone_color(gw.state_tone, theme);

    let status_caption = gw
        .uptime_label
        .as_ref()
        .map(|u| format!("{} {u}", locale.tr("Up", "已运行", "已執行")))
        .unwrap_or_else(|| gw.state_label.clone());

    let keys_caption = if gw.ready_keys < gw.total_keys {
        locale.tr(
            "Some Keys cooling or invalid",
            "部分 Key 冷却中或已失效",
            "部分 Key 冷卻中或已失效",
        )
    } else {
        locale.tr("All available", "全部可用", "全部可用")
    };

    let success_caption = if gw.traffic.total == 0 {
        locale
            .tr("No traffic yet", "还没有流量", "還沒有流量")
            .to_string()
    } else {
        format!(
            "{} {:.0}%",
            locale.tr("Success", "成功率", "成功率"),
            gw.traffic.succeeded as f64 * 100.0 / gw.traffic.total as f64
        )
    };

    // 4-Column Hairline-Divided KPI Strip (zero nested boxes)
    let kpis = ws_kpi_strip(
        vec![
            ws_stat_tile(
                locale.tr("Status", "状态", "狀態"),
                gw.state_label.clone(),
                status_caption,
                Some(state_color),
                theme,
            ),
            ws_stat_tile(
                locale.tr("Keys ready", "可用 Key", "可用 Key"),
                format!("{}/{}", gw.ready_keys, gw.total_keys),
                keys_caption,
                (gw.ready_keys < gw.total_keys).then_some(theme.warning),
                theme,
            ),
            ws_stat_tile(
                locale.tr("Route groups", "路由组", "路由組"),
                gw.route_group_count.to_string(),
                locale.tr_fmt(
                    "{count} models served",
                    "{count} 个模型对外提供",
                    "{count} 個模型對外提供",
                    &[("count", gw.served_model_count.to_string())],
                ),
                None,
                theme,
            ),
            ws_stat_tile(
                locale.tr("Requests", "请求", "請求"),
                gw.traffic.total.to_string(),
                success_caption,
                None,
                theme,
            ),
        ],
        theme,
    );

    // Traffic extra footer: flat hairline-divided row + Top Providers & Top Models
    let sub_metrics = [
        ws_stat_tile(
            locale.tr("Failovers", "故障转移", "容錯移轉"),
            gw.traffic.failovers.to_string(),
            locale.tr_fmt(
                "{n} in flight",
                "{n} 个进行中",
                "{n} 個進行中",
                &[("n", inflight.to_string())],
            ),
            None,
            theme,
        ),
        ws_stat_tile(
            locale.tr("Tokens in", "输入 Token", "輸入 Token"),
            format_compact_tokens(gw.traffic.input_tokens),
            locale.tr_fmt(
                "{n} from cache",
                "{n} 来自缓存",
                "{n} 來自快取",
                &[("n", format_compact_tokens(gw.traffic.cached_tokens))],
            ),
            None,
            theme,
        ),
        ws_stat_tile(
            locale.tr("Tokens out", "输出 Token", "輸出 Token"),
            format_compact_tokens(gw.traffic.output_tokens),
            locale.tr("Observed locally", "本地观测", "本機觀測"),
            None,
            theme,
        ),
    ];
    let mut sub_row = view().w_full().flex_row().flex_wrap().items_stretch();
    for (idx, cell) in sub_metrics.into_iter().enumerate() {
        let mut wrap = view().flex_1().min_w(px(140.0)).flex_col();
        if idx > 0 {
            wrap = wrap.border_l_1().border_color(theme.divider_border);
        }
        sub_row = sub_row.child(wrap.child(cell));
    }

    let traffic_extra = view()
        .w_full()
        .flex_col()
        .child(sub_row)
        .child(
            view()
                .w_full()
                .border_t_1()
                .border_color(theme.divider_border)
                .px(px(16.0))
                .py(px(14.0))
                .flex_row()
                .flex_wrap()
                .items_start()
                .gap(px(24.0))
                .child(render_ranking_column(
                    locale.tr("Top Providers", "请求最多的供应商", "請求最多的供應商"),
                    &gw.top_providers,
                    theme,
                ))
                .child(render_ranking_column(
                    locale.tr("Top models", "请求最多的模型", "請求最多的模型"),
                    &gw.top_models,
                    theme,
                )),
        )
        .into_element();

    let traffic_card = ws_traffic_card(
        &gw.traffic,
        snap.providers_section.traffic_range,
        Some(traffic_extra),
        locale,
        theme,
        bridge.clone(),
    );

    // Address copy card
    let addr_copy = gw.base_url.clone();
    let b_copy = bridge.clone();
    let copy_notice = locale
        .tr("Gateway address copied", "已复制网关地址", "已複製閘道位址")
        .to_string();
    let address_card = section_card(
        Some(locale.tr("Address", "地址", "位址")),
        Some(locale.tr(
            "An Agent that uses a route group points here instead of at a vendor. Vibex manages it.",
            "使用路由组的 Agent 会指向这里，而不是厂商地址；该地址由 Vibex 管理。",
            "使用路由組的 Agent 會指向這裡，而不是廠商位址；該位址由 Vibex 管理。",
        )),
        None,
        vec![
            view()
                .w_full()
                .min_w(px(0.0))
                .overflow_hidden()
                .px(px(14.0))
                .py(px(10.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    text(gw.base_url.clone().unwrap_or_else(|| {
                        locale.tr("Not listening", "未监听", "未監聽").to_string()
                    }))
                    .flex_1()
                    .min_w(px(0.0))
                    .text_size(px(12.5))
                    .font_family("monospace")
                    .text_color(theme.fg)
                    .truncate(),
                )
                .child(ghost_btn(
                    locale.tr("Copy", "复制", "複製"),
                    Some(icons::copy()),
                    false,
                    addr_copy.is_none(),
                    26.0,
                    theme,
                    move || {
                        if let Some(addr) = addr_copy.clone() {
                            b_copy.send(ManagementCommand::CopyToClipboard {
                                text: addr,
                                notice: copy_notice.clone(),
                            });
                        }
                    },
                ))
                .into_element(),
        ],
        theme,
    );

    // Static 3-Column Gateway Topology (Agents -> Gateway -> Targets, zero animation)
    let topology_card = render_static_topology_card(gw, inflight, locale, theme);

    // Models served by route group
    let mut served_rows: Vec<AnyElement> = Vec::new();
    for group in &gw.served_groups {
        let mut chips = view().w_full().flex_row().flex_wrap().gap(px(5.0));
        for model in group.models.iter().take(8) {
            chips = chips.child(muted_pill(model.clone(), true, theme));
        }
        if group.models.len() > 8 {
            chips = chips.child(muted_pill(
                format!("+{}", group.models.len() - 8),
                true,
                theme,
            ));
        }

        let b_jump = bridge.clone();
        let rg_id = group.route_id.clone();
        let name_node: AnyElement = if let Some(rid) = rg_id {
            button()
                .on_press(move || {
                    b_jump.send(ManagementCommand::SelectWorkspaceRouteGroup {
                        route_id: rid.clone(),
                    });
                })
                .child(
                    text(group.group_name.clone())
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg)
                        .truncate(),
                )
                .into_element()
        } else {
            text(group.group_name.clone())
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg)
                .truncate()
                .into_element()
        };

        served_rows.push(
            view()
                .w_full()
                .px(px(14.0))
                .py(px(11.0))
                .flex_col()
                .gap(px(7.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            svg(icons::route())
                                .size(px(14.0))
                                .text_color(theme.fg_muted),
                        )
                        .child(name_node),
                )
                .child(chips)
                .into_element(),
        );
    }
    if served_rows.is_empty() {
        served_rows.push(
            view()
                .p(px(14.0))
                .child(
                    text(locale.tr(
                        "Nothing yet. Create a route group and its models are served here.",
                        "还没有。新建路由组后，它的模型就会由这里提供。",
                        "還沒有。新增路由組後，它的模型就會由這裡提供。",
                    ))
                    .text_size(px(12.0))
                    .text_color(theme.fg_muted),
                )
                .into_element(),
        );
    }

    let mut served_list = view().w_full().flex_col();
    for (idx, row) in served_rows.into_iter().enumerate() {
        if idx > 0 {
            served_list = served_list.child(
                view()
                    .w_full()
                    .px(px(14.0))
                    .child(view().w_full().h(px(1.0)).bg(theme.divider_border)),
            );
        }
        served_list = served_list.child(row);
    }

    let served_card = section_card(
        Some(locale.tr("Models served", "对外提供的模型", "對外提供的模型")),
        None,
        None,
        vec![served_list.into_element()],
        theme,
    );

    view()
        .w_full()
        .flex_col()
        .gap(px(16.0))
        .child(kpis)
        .child(traffic_card)
        .child(address_card)
        .child(topology_card)
        .child(served_card)
        .into_element()
}

fn render_ranking_column(
    title: &'static str,
    entries: &[RankedTrafficRowView],
    theme: NshTheme,
) -> AnyElement {
    let max_req = entries.first().map(|e| e.requests).unwrap_or(1).max(1) as f32;
    let mut col = view()
        .flex_1()
        .min_w(px(210.0))
        .flex_col()
        .gap(px(8.0))
        .child(
            text(title)
                .text_size(px(11.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg_muted),
        );

    if entries.is_empty() {
        col = col.child(text("—").text_size(px(12.0)).text_color(theme.fg_muted));
    } else {
        for row in entries.iter().take(5) {
            let pct = (row.requests as f32 / max_req).clamp(0.06, 1.0);
            col = col.child(
                view()
                    .w_full()
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        view()
                            .w_full()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                text(row.label.clone())
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .text_size(px(11.5))
                                    .text_color(theme.fg)
                                    .truncate(),
                            )
                            .child(
                                text(row.requests.to_string())
                                    .flex_shrink_0()
                                    .text_size(px(11.5))
                                    .tabular_nums()
                                    .text_color(theme.fg_muted),
                            ),
                    )
                    .child(
                        view()
                            .w_full()
                            .h(px(4.0))
                            .rounded_full()
                            .bg(theme.surface_elevated)
                            .child(
                                view()
                                    .h_full()
                                    .w(pct_width(pct))
                                    .rounded_full()
                                    .bg(with_alpha(theme.primary, 0.75)),
                            ),
                    ),
            );
        }
    }
    col.into_element()
}

fn pct_width(fraction: f32) -> Length {
    Length::Definite(relative(fraction.clamp(0.0, 1.0)))
}

fn render_static_topology_card(
    gw: &crate::bridge::GatewayDetailView,
    inflight: usize,
    locale: NshLocale,
    theme: NshTheme,
) -> AnyElement {
    let mut agents_col = view()
        .flex_1()
        .min_w(px(150.0))
        .flex_col()
        .gap(px(6.0))
        .child(
            text(locale.tr("Agents", "Agent", "Agent"))
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg_muted),
        );
    if gw.topology.agents.is_empty() {
        agents_col = agents_col.child(
            view().px(px(4.0)).py(px(8.0)).child(
                text(locale.tr("No bound Agents", "暂无绑定 Agent", "暫無綁定 Agent"))
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted),
            ),
        );
    } else {
        for (idx, (_, label, brand)) in gw.topology.agents.iter().take(6).enumerate() {
            let mut row = view()
                .w_full()
                .px(px(6.0))
                .py(px(7.0))
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(icons::agent_brand_logo(
                    brand,
                    false,
                    14.0,
                    theme.fg,
                    theme.fg_muted,
                ))
                .child(
                    text(label.clone())
                        .text_size(px(12.0))
                        .text_color(theme.fg)
                        .truncate(),
                );
            if idx > 0 {
                row = row.border_t_1().border_color(theme.divider_border);
            }
            agents_col = agents_col.child(row);
        }
    }

    let center_col = view()
        .w(px(180.0))
        .flex_shrink_0()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .child(
            tonal_tile(theme)
                .w_full()
                .p(px(12.0))
                .flex_col()
                .items_center()
                .gap(px(4.0))
                .child(
                    svg(icons::server())
                        .size(px(18.0))
                        .text_color(health_tone_color(gw.state_tone, theme)),
                )
                .child(
                    text(gw.display_name.clone())
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg)
                        .truncate(),
                )
                .child(status_pill(
                    locale.tr_fmt(
                        "{n} in flight",
                        "{n} 进行中",
                        "{n} 進行中",
                        &[("n", inflight.to_string())],
                    ),
                    if inflight > 0 {
                        theme.success
                    } else {
                        theme.fg_muted
                    },
                    inflight > 0,
                    theme,
                )),
        );

    let mut targets_col = view()
        .flex_1()
        .min_w(px(150.0))
        .flex_col()
        .gap(px(6.0))
        .child(
            text(locale.tr(
                "Route groups & Providers",
                "路由组与供应商",
                "路由組與供應商",
            ))
            .text_size(px(11.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.fg_muted),
        );
    if gw.topology.targets.is_empty() {
        targets_col = targets_col.child(
            view().px(px(4.0)).py(px(8.0)).child(
                text(locale.tr("No active targets", "暂无目标", "暫無目標"))
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted),
            ),
        );
    } else {
        for (idx, (_, label, enabled)) in gw.topology.targets.iter().take(6).enumerate() {
            let mut row = view()
                .w_full()
                .px(px(6.0))
                .py(px(7.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    text(label.clone())
                        .text_size(px(12.0))
                        .text_color(if *enabled { theme.fg } else { theme.fg_muted })
                        .truncate(),
                )
                .when(!*enabled, |el| {
                    el.child(muted_pill(
                        locale.tr("Off", "已停用", "已停用"),
                        false,
                        theme,
                    ))
                });
            if idx > 0 {
                row = row.border_t_1().border_color(theme.divider_border);
            }
            targets_col = targets_col.child(row);
        }
    }

    section_card(
        Some(locale.tr("Topology", "路由拓扑", "路由拓撲")),
        None,
        None,
        vec![
            view()
                .w_full()
                .p(px(10.0))
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(12.0))
                .child(agents_col)
                .child(text("→").text_size(px(14.0)).text_color(theme.fg_muted))
                .child(center_col)
                .child(text("→").text_size(px(14.0)).text_color(theme.fg_muted))
                .child(targets_col)
                .into_element(),
        ],
        theme,
    )
    .into_element()
}

// ── Gateway Keys Tab ─────────────────────────────────────────────────────────

fn render_gateway_keys_tab(
    snap: &ManagementSnapshot,
    local: ProvidersLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let busy = snap.providers_section.busy;
    let gw = &snap.providers_section.gateway_detail;
    let replace_target = local.gw_key_replace_target.get();
    let limits_target = local.gw_key_limits_target.get();

    let mut cards: Vec<AnyElement> = Vec::new();
    for upstream in &gw.upstream_keys {
        let pid_open = upstream.provider_id.clone();
        let b_open = bridge.clone();
        let open_btn = ghost_btn(
            locale.tr("Open Provider", "打开供应商", "開啟供應商"),
            None,
            false,
            false,
            26.0,
            theme,
            move || {
                b_open.send(ManagementCommand::SetProviderDetailTab {
                    tab: ProviderDetailTab::Keys,
                });
                b_open.send(ManagementCommand::SelectWorkspaceProvider {
                    profile_id: pid_open.clone(),
                });
            },
        );

        let mut rows: Vec<AnyElement> = Vec::new();
        if upstream.keys.is_empty() {
            rows.push(
                view()
                    .p(px(10.0))
                    .child(
                        text(locale.tr(
                            "No Key: this Provider cannot answer a request.",
                            "没有 Key：该供应商无法响应请求。",
                            "沒有 Key：該供應商無法回應請求。",
                        ))
                        .text_size(px(12.0))
                        .text_color(theme.warning),
                    )
                    .into_element(),
            );
        } else {
            let key_count = upstream.keys.len();
            for key in &upstream.keys {
                let is_invalid = key.key_state == Some(GatewayKeyState::Invalid);
                let state_pill = match key.key_state {
                    Some(GatewayKeyState::Ready) => status_pill(
                        locale.tr("Active", "可用", "可用"),
                        theme.success,
                        true,
                        theme,
                    ),
                    Some(GatewayKeyState::Cooling { .. }) => status_pill(
                        key.cooldown_until_label.clone().unwrap_or_else(|| {
                            locale.tr("Cooling down", "冷却中", "冷卻中").to_string()
                        }),
                        theme.warning,
                        true,
                        theme,
                    ),
                    Some(GatewayKeyState::Invalid) => status_pill(
                        locale.tr("Invalid", "已失效", "已失效"),
                        theme.danger,
                        true,
                        theme,
                    ),
                    Some(GatewayKeyState::Disabled) | None => status_pill(
                        locale.tr("Off", "已停用", "已停用"),
                        theme.fg_muted,
                        false,
                        theme,
                    ),
                };

                let pid = upstream.provider_id.clone();
                let cid = key.id.clone();

                let b_reveal = bridge.clone();
                let pid_rev = pid.clone();
                let cid_rev = cid.clone();
                let revealed = key.revealed_secret.is_some();

                let b_retry = bridge.clone();
                let pid_retry = pid.clone();
                let cid_retry = cid.clone();

                let b_toggle = bridge.clone();
                let pid_tog = pid.clone();
                let cid_tog = cid.clone();
                let key_enabled = key.enabled;

                let b_pref = bridge.clone();
                let pid_pref = pid.clone();
                let cid_pref = cid.clone();

                let pid_rep = pid.clone();
                let cid_rep = cid.clone();
                let pid_rep_btn = pid.clone();
                let cid_rep_btn = cid.clone();

                let pid_lim = pid.clone();
                let cid_lim = cid.clone();
                let init_conc = key
                    .max_concurrency
                    .map(|v| v.to_string())
                    .unwrap_or_default();
                let init_rpm = key.max_rpm.map(|v| v.to_string()).unwrap_or_default();

                let b_rm = bridge.clone();
                let pid_rm = pid.clone();
                let cid_rm = cid.clone();

                let displayed_secret = key
                    .revealed_secret
                    .clone()
                    .unwrap_or_else(|| key.masked_hint.clone());

                let mut trailing = view()
                    .flex_row()
                    .items_center()
                    .flex_wrap()
                    .gap(px(6.0))
                    .flex_shrink_0();

                if key.preferred {
                    trailing = trailing.child(status_pill(
                        locale.tr("Preferred", "优先", "優先"),
                        theme.primary,
                        false,
                        theme,
                    ));
                }
                trailing = trailing.child(state_pill);

                if is_invalid {
                    trailing = trailing
                        .child(secondary_btn(
                            locale.tr("Retry", "重试", "重試"),
                            None,
                            busy,
                            true,
                            24.0,
                            theme,
                            move || {
                                b_retry.send(ManagementCommand::RetryGatewayKey {
                                    profile_id: pid_retry.clone(),
                                    credential_id: cid_retry.clone(),
                                });
                            },
                        ))
                        .child(secondary_btn(
                            locale.tr("Replace", "更换", "更換"),
                            None,
                            busy,
                            true,
                            24.0,
                            theme,
                            move || {
                                local
                                    .gw_key_replace_target
                                    .set(Some((pid_rep_btn.clone(), cid_rep_btn.clone())));
                                local.gw_key_replace_value.set(String::new());
                            },
                        ));
                }

                if key.can_reveal {
                    trailing = trailing.child(icon_btn(
                        if revealed {
                            icons::eye_off()
                        } else {
                            icons::eye()
                        },
                        24.0,
                        13.0,
                        theme.fg_muted,
                        busy || key.revealing,
                        theme,
                        move || {
                            b_reveal.send(ManagementCommand::RevealProviderKey {
                                profile_id: pid_rev.clone(),
                                credential_id: cid_rev.clone(),
                                reveal: !revealed,
                            });
                        },
                    ));
                }
                trailing = trailing
                    .child(ghost_btn(
                        locale.tr("Prefer", "优先", "優先"),
                        None,
                        key.preferred,
                        busy,
                        24.0,
                        theme,
                        move || {
                            b_pref.send(ManagementCommand::PreferProviderKey {
                                profile_id: pid_pref.clone(),
                                credential_id: cid_pref.clone(),
                            });
                        },
                    ))
                    .when(!is_invalid, |el| {
                        el.child(ghost_btn(
                            locale.tr("Replace", "更换", "更換"),
                            None,
                            false,
                            busy,
                            24.0,
                            theme,
                            move || {
                                local
                                    .gw_key_replace_target
                                    .set(Some((pid_rep.clone(), cid_rep.clone())));
                                local.gw_key_replace_value.set(String::new());
                            },
                        ))
                    })
                    .child(ghost_btn(
                        locale.tr("Limits", "限流", "限流"),
                        None,
                        false,
                        busy,
                        24.0,
                        theme,
                        move || {
                            local
                                .gw_key_limits_target
                                .set(Some((pid_lim.clone(), cid_lim.clone())));
                            local.gw_key_limits_concurrency.set(init_conc.clone());
                            local.gw_key_limits_rpm.set(init_rpm.clone());
                        },
                    ))
                    .child(toggle_switch(key_enabled, busy, theme, move || {
                        b_toggle.send(ManagementCommand::SetProviderKeyEnabled {
                            profile_id: pid_tog.clone(),
                            credential_id: cid_tog.clone(),
                            enabled: !key_enabled,
                        });
                    }))
                    .child(icon_btn(
                        icons::trash(),
                        24.0,
                        13.0,
                        theme.danger,
                        busy,
                        theme,
                        move || {
                            if key_count <= 1 {
                                confirm_modal.set(Some(ConfirmModalState::RemoveLastProviderKey {
                                    profile_id: pid_rm.clone(),
                                    credential_id: cid_rm.clone(),
                                }));
                            } else {
                                b_rm.send(ManagementCommand::RemoveProviderKey {
                                    profile_id: pid_rm.clone(),
                                    credential_id: cid_rm.clone(),
                                });
                            }
                        },
                    ));

                let mut row_block = tonal_tile(theme)
                    .w_full()
                    .px(px(12.0))
                    .py(px(10.0))
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        view()
                            .w_full()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(10.0))
                            .child(
                                view()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .min_w(px(0.0))
                                    .flex_1()
                                    .overflow_hidden()
                                    .child(
                                        view()
                                            .w_full()
                                            .min_w(px(0.0))
                                            .overflow_hidden()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(6.0))
                                            .children(key.display_name.clone().map(|n| {
                                                text(n)
                                                    .flex_shrink(1.0)
                                                    .min_w(px(0.0))
                                                    .text_size(px(12.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(theme.fg)
                                                    .truncate()
                                            }))
                                            .child(
                                                text(displayed_secret)
                                                    .flex_shrink(1.0)
                                                    .min_w(px(0.0))
                                                    .text_size(px(12.0))
                                                    .font_family("monospace")
                                                    .text_color(theme.fg_secondary)
                                                    .truncate(),
                                            ),
                                    )
                                    .child(
                                        text(format!(
                                            "{} {}",
                                            format_compact_tokens(key.tokens_used),
                                            locale.tr("tokens used", "Token 已用", "Token 已用")
                                        ))
                                        .text_size(px(11.0))
                                        .tabular_nums()
                                        .text_color(theme.fg_muted),
                                    ),
                            )
                            .child(trailing),
                    );

                // Inline Replace drawer
                if replace_target.as_ref() == Some(&(pid.clone(), cid.clone())) {
                    let b_save = bridge.clone();
                    let pid_s = pid.clone();
                    let cid_s = cid.clone();
                    row_block = row_block.child(
                        view()
                            .w_full()
                            .p(px(8.0))
                            .rounded(px(8.0))
                            .bg(theme.surface_card)
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(view().flex_1().min_w(px(0.0)).child(secret_field(
                                move || local.gw_key_replace_value.get(),
                                locale.tr("New API Key", "输入新的 API Key", "輸入新的 API Key"),
                                local.gw_key_replace_revealed,
                                false,
                                None,
                                theme,
                                move |v| local.gw_key_replace_value.set(v),
                                None,
                            )))
                            .child(primary_btn(
                                locale.tr("Save", "保存", "儲存"),
                                None,
                                busy,
                                28.0,
                                theme,
                                move || {
                                    let secret = local.gw_key_replace_value.get_untracked();
                                    if !secret.trim().is_empty() {
                                        b_save.send(ManagementCommand::ReplaceProviderKey {
                                            profile_id: pid_s.clone(),
                                            credential_id: cid_s.clone(),
                                            secret,
                                        });
                                        local.gw_key_replace_target.set(None);
                                    }
                                },
                            ))
                            .child(ghost_btn(
                                locale.tr("Cancel", "取消", "取消"),
                                None,
                                false,
                                false,
                                28.0,
                                theme,
                                move || local.gw_key_replace_target.set(None),
                            )),
                    );
                }

                // Inline Limits drawer
                if limits_target.as_ref() == Some(&(pid.clone(), cid.clone())) {
                    let b_lim = bridge.clone();
                    let pid_l = pid.clone();
                    let cid_l = cid.clone();
                    row_block = row_block.child(
                        view()
                            .w_full()
                            .p(px(8.0))
                            .rounded(px(8.0))
                            .bg(theme.surface_card)
                            .flex_row()
                            .items_center()
                            .flex_wrap()
                            .gap(px(8.0))
                            .child(text_field(
                                move || local.gw_key_limits_concurrency.get(),
                                locale.tr("Max concurrency", "最大并发数", "最大並發數"),
                                false,
                                false,
                                false,
                                Some(140.0),
                                theme,
                                move |v| local.gw_key_limits_concurrency.set(v),
                            ))
                            .child(text_field(
                                move || local.gw_key_limits_rpm.get(),
                                locale.tr("Max RPM", "每分钟请求上限", "每分鐘請求上限"),
                                false,
                                false,
                                false,
                                Some(140.0),
                                theme,
                                move |v| local.gw_key_limits_rpm.set(v),
                            ))
                            .child(primary_btn(
                                locale.tr("Save", "保存", "儲存"),
                                None,
                                busy,
                                28.0,
                                theme,
                                move || {
                                    let conc = local
                                        .gw_key_limits_concurrency
                                        .get_untracked()
                                        .trim()
                                        .parse::<u32>()
                                        .ok();
                                    let rpm = local
                                        .gw_key_limits_rpm
                                        .get_untracked()
                                        .trim()
                                        .parse::<u32>()
                                        .ok();
                                    b_lim.send(ManagementCommand::SaveProviderKeyLimits {
                                        profile_id: pid_l.clone(),
                                        credential_id: cid_l.clone(),
                                        max_concurrency: conc,
                                        max_rpm: rpm,
                                    });
                                    local.gw_key_limits_target.set(None);
                                },
                            ))
                            .child(ghost_btn(
                                locale.tr("Cancel", "取消", "取消"),
                                None,
                                false,
                                false,
                                28.0,
                                theme,
                                move || local.gw_key_limits_target.set(None),
                            )),
                    );
                }

                rows.push(row_block.into_element());
            }
        }

        let card_head = view()
            .w_full()
            .px(px(12.0))
            .pt(px(10.0))
            .pb(px(6.0))
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .min_w(px(0.0))
                    .flex_1()
                    .child(ws_bare_provider_mark(&upstream.provider_brand, 18.0, theme))
                    .child(
                        text(upstream.provider_name.clone())
                            .text_size(px(13.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg)
                            .truncate(),
                    )
                    .child(muted_pill(
                        format!("{} Key", upstream.keys.len()),
                        true,
                        theme,
                    )),
            )
            .child(open_btn);

        cards.push(
            tonal_card(theme)
                .w_full()
                .flex_col()
                .pb(px(8.0))
                .child(card_head)
                .child(
                    view()
                        .w_full()
                        .px(px(8.0))
                        .flex_col()
                        .gap(px(6.0))
                        .children(rows),
                )
                .into_element(),
        );
    }

    if cards.is_empty() {
        cards.push(
            section_card(
                Some(locale.tr("Keys", "Key", "Key")),
                None,
                None,
                vec![
                    view()
                        .p(px(12.0))
                        .child(
                            text(locale.tr(
                                "No Provider is in a route group yet. Keys appear here once one is.",
                                "还没有供应商加入路由组；加入后它的 Key 会出现在这里。",
                                "還沒有供應商加入路由組；加入後它的 Key 會出現在這裡。",
                            ))
                            .text_size(px(12.0))
                            .text_color(theme.fg_muted),
                        )
                        .into_element(),
                ],
                theme,
            )
            .into_element(),
        );
    }

    view()
        .w_full()
        .flex_col()
        .gap(px(14.0))
        .child(
            text(locale.tr(
                "Every Key of every Provider a route group uses. The gateway rotates between those turned on and rests the ones that fail.",
                "路由组所用供应商的全部 Key。网关在已启用的 Key 之间轮换，并让失败的 Key 冷却。",
                "路由組所用供應商的全部 Key。閘道在已啟用的 Key 之間輪換，並讓失敗的 Key 冷卻。",
            ))
            .text_size(px(12.0))
            .text_color(theme.fg_muted),
        )
        .children(cards)
        .into_element()
}

// ── Gateway Settings Tab ─────────────────────────────────────────────────────

fn render_gateway_settings_tab(
    snap: &ManagementSnapshot,
    local: ProvidersLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let busy = snap.providers_section.busy;
    let gs = &snap.providers_section.gateway_detail.settings;

    // 1. Token ceiling
    let active_win = local.gw_token_limit_window.get();
    let win_idx = GatewayTokenWindow::ALL
        .iter()
        .position(|w| *w == active_win)
        .unwrap_or(0);
    let win_seg = segmented_control(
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
                local.gw_token_limit_window.set(w);
            }
        },
    );

    let b_limit = bridge.clone();
    let token_limit_card = section_card(
        Some(locale.tr("Token ceiling", "Token 上限", "Token 上限")),
        Some(locale.tr(
            "A local ceiling for the whole gateway, counted from the tokens it observed. A route group may set its own.",
            "整个网关的本地上限，按网关观测到的 Token 计数；路由组可以另设上限。",
            "整個閘道的本機上限，按閘道觀測到的 Token 計數；路由組可以另設上限。",
        )),
        Some(
            muted_pill(
                if gs.has_token_limit {
                    format!(
                        "{} / {}",
                        gs.token_limit_amount,
                        token_window_label(gs.token_limit_window, locale)
                    )
                } else {
                    locale.tr("Not limited", "不限制", "不限制").to_string()
                },
                false,
                theme,
            )
            .into_element(),
        ),
        vec![
            view()
                .w_full()
                .p(px(10.0))
                .flex_row()
                .items_center()
                .flex_wrap()
                .gap(px(8.0))
                .child(text_field(
                    move || local.gw_token_limit_amount.get(),
                    locale.tr("Tokens", "Token 数", "Token 數"),
                    false,
                    false,
                    true,
                    Some(180.0),
                    theme,
                    move |v| local.gw_token_limit_amount.set(v),
                ))
                .child(win_seg)
                .child(primary_btn(
                    locale.tr("Save", "保存", "儲存"),
                    None,
                    busy,
                    30.0,
                    theme,
                    move || {
                        b_limit.send(ManagementCommand::SaveGatewayTokenLimit {
                            amount: local.gw_token_limit_amount.get_untracked(),
                            window: local.gw_token_limit_window.get_untracked(),
                        });
                    },
                ))
                .when(gs.has_token_limit, |el| {
                    el.child(ghost_btn(
                        locale.tr("Remove", "移除", "移除"),
                        None,
                        false,
                        busy,
                        30.0,
                        theme,
                        move || {
                            confirm_modal.set(Some(ConfirmModalState::ClearGatewayTokenLimit));
                        },
                    ))
                })
                .into_element(),
        ],
        theme,
    );

    // 2. Request headers (User-Agent forwarding mode, applied immediately)
    let ua_idx = match gs.user_agent_mode {
        GatewayUserAgentMode::PassThrough => 0,
        GatewayUserAgentMode::GatewayDefault => 1,
    };
    let b_ua = bridge.clone();
    let request_headers_card = section_card(
        Some(locale.tr("Request headers", "请求头", "請求標頭")),
        Some(locale.tr(
            "Choose which User-Agent header the gateway sends upstream when a Provider has no override.",
            "选择供应商未单独覆盖时，网关向上游发送的 User-Agent 请求头。",
            "選擇供應商未單獨覆蓋時，閘道向上游傳送的 User-Agent 請求標頭。",
        )),
        None,
        vec![
            view()
                .w_full()
                .p(px(8.0))
                .child(
                    tonal_tile(theme)
                        .w_full()
                        .px(px(12.0))
                        .py(px(9.0))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .child(
                            text("User-Agent")
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg),
                        )
                        .child(segmented_control(
                            vec![
                                SegmentItem::text(locale.tr(
                                    "Agent CLI",
                                    "Agent CLI 原生",
                                    "Agent CLI 原生",
                                )),
                                SegmentItem::text(locale.tr(
                                    "Vibex",
                                    "Vibex 网关",
                                    "Vibex 閘道",
                                )),
                            ],
                            ua_idx,
                            true,
                            28.0,
                            busy,
                            theme,
                            move |idx| {
                                let mode = if idx == 1 {
                                    GatewayUserAgentMode::GatewayDefault
                                } else {
                                    GatewayUserAgentMode::PassThrough
                                };
                                b_ua.send(ManagementCommand::SetGatewayUserAgentMode { mode });
                            },
                        )),
                )
                .into_element(),
        ],
        theme,
    );

    // 3. Protocol translation (4 switches, applied immediately)
    let directions = [
        (
            "openai-chat",
            "OpenAI Chat Completions",
            gs.translate_openai_chat,
        ),
        (
            "openai-responses",
            "OpenAI Responses",
            gs.translate_openai_responses,
        ),
        (
            "anthropic-messages",
            "Anthropic Messages",
            gs.translate_anthropic_messages,
        ),
        ("google-gemini", "Google Gemini", gs.translate_google_gemini),
    ];

    let mut proto_rows: Vec<AnyElement> = Vec::new();
    for (key, label, checked) in directions {
        let b_proto = bridge.clone();
        proto_rows.push(
            tonal_tile(theme)
                .w_full()
                .px(px(12.0))
                .py(px(9.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    text(label)
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg),
                )
                .child(toggle_switch(checked, busy, theme, move || {
                    b_proto.send(ManagementCommand::SetGatewayProtocolTranslation {
                        protocol: key.to_string(),
                        enabled: !checked,
                    });
                }))
                .into_element(),
        );
    }

    let translation_card = section_card(
        Some(locale.tr("Protocol translation", "协议转换", "協定轉換")),
        Some(locale.tr(
            "Used only when the Agent and the upstream speak different protocols. A direction turned off answers 400 instead of sending a mangled request.",
            "只有 Agent 与上游协议不同时才会转换。关闭某个方向后，需要它的请求会直接返回 400，而不是被转换坏后继续发送。",
            "只有 Agent 與上游協定不同時才會轉換。關閉某個方向後，需要它的請求會直接回傳 400，而不是被轉換壞後繼續傳送。",
        )),
        None,
        vec![
            view()
                .w_full()
                .p(px(8.0))
                .flex_col()
                .gap(px(6.0))
                .children(proto_rows)
                .into_element(),
        ],
        theme,
    );

    // 3. Alerts and default timeouts (8 inputs + Save)
    let fields: [(&'static str, &'static str, Signal<String>); 8] = [
        (
            locale.tr("Error-rate alert", "错误率告警", "錯誤率警示"),
            "%",
            local.gw_error_rate_alert,
        ),
        (
            locale.tr("Latency alert", "延迟告警", "延遲警示"),
            "ms",
            local.gw_latency_alert,
        ),
        (
            locale.tr("Connect timeout", "连接超时", "連線逾時"),
            "ms",
            local.gw_connect_timeout,
        ),
        (
            locale.tr("Request timeout", "请求超时", "請求逾時"),
            "ms",
            local.gw_request_timeout,
        ),
        (
            locale.tr("Stream idle timeout", "流空闲超时", "串流閒置逾時"),
            "ms",
            local.gw_stream_idle_timeout,
        ),
        (
            locale.tr("Rate-limit cooldown", "限流冷却", "限流冷卻"),
            "ms",
            local.gw_rate_limit_cooldown,
        ),
        (
            locale.tr("Upstream-error cooldown", "上游错误冷却", "上游錯誤冷卻"),
            "ms",
            local.gw_upstream_error_cooldown,
        ),
        (
            locale.tr("Proxy-error cooldown", "代理错误冷却", "代理錯誤冷卻"),
            "ms",
            local.gw_proxy_error_cooldown,
        ),
    ];

    let mut grid = view().w_full().flex_row().flex_wrap().gap(px(12.0));
    for (label, unit, sig) in fields {
        grid = grid.child(
            view()
                .w(px(192.0))
                .flex_col()
                .gap(px(5.0))
                .child(
                    text(format!("{label} ({unit})"))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_secondary),
                )
                .child(text_field(
                    move || sig.get(),
                    unit,
                    false,
                    false,
                    true,
                    None,
                    theme,
                    move |v| sig.set(v),
                )),
        );
    }

    let b_defaults = bridge;
    let defaults_card = section_card(
        Some(locale.tr("Alerts and timeouts", "告警与超时", "警示與逾時")),
        Some(locale.tr(
            "Thresholds that raise a warning and the timeouts used when a Provider sets none. Empty leaves a value unset.",
            "触发告警的阈值，以及供应商未设置时使用的超时；留空表示不设置。",
            "觸發警示的閾值，以及供應商未設定時使用的逾時；留空表示不設定。",
        )),
        None,
        vec![
            view()
                .w_full()
                .p(px(10.0))
                .flex_col()
                .gap(px(12.0))
                .child(grid)
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .justify_end()
                        .child(primary_btn(
                            locale.tr("Save", "保存", "儲存"),
                            None,
                            busy,
                            30.0,
                            theme,
                            move || {
                                b_defaults.send(ManagementCommand::SaveGatewaySettings(
                                    GatewaySettingsSubmit {
                                        error_rate_alert_pct: local
                                            .gw_error_rate_alert
                                            .get_untracked(),
                                        latency_alert_ms: local.gw_latency_alert.get_untracked(),
                                        connect_timeout_ms: local
                                            .gw_connect_timeout
                                            .get_untracked(),
                                        request_timeout_ms: local
                                            .gw_request_timeout
                                            .get_untracked(),
                                        stream_idle_timeout_ms: local
                                            .gw_stream_idle_timeout
                                            .get_untracked(),
                                        rate_limit_cooldown_ms: local
                                            .gw_rate_limit_cooldown
                                            .get_untracked(),
                                        upstream_error_cooldown_ms: local
                                            .gw_upstream_error_cooldown
                                            .get_untracked(),
                                        proxy_error_cooldown_ms: local
                                            .gw_proxy_error_cooldown
                                            .get_untracked(),
                                    },
                                ));
                            },
                        )),
                )
                .into_element(),
        ],
        theme,
    );

    view()
        .w_full()
        .flex_col()
        .gap(px(16.0))
        .child(token_limit_card)
        .child(request_headers_card)
        .child(translation_card)
        .child(defaults_card)
        .into_element()
}
