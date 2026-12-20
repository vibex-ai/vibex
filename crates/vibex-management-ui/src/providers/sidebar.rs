//! Unified full-canvas Providers, Route Groups & Model Gateway overview stage.
//!
//! Shares the exact `1120px` centered workbench rhythm, compact header,
//! single-row filter/search dock, and 3-column precision cards used across
//! Agents, MCP, Skills, and Prompts while preserving every Provider workbench
//! contract: favorites-first sort, 7 status filters, 4 sorts, multi-select
//! batch actions (Route Groups deleted before Shared Providers), recommended
//! route groups, keyboard navigation, and `models.dev` catalog refresh.

use std::collections::BTreeSet;
use std::sync::Arc;

use nsh_base::button;
use nsh_core::prelude::*;
use vibex_core::RouteStrategy;
use vibex_nsh_ui::{
    NshLocale, NshTheme, SegmentItem, accent_cta_btn, anchored_menu_overlay, card_grid,
    card_grid_columns, centered_stage, danger_btn, empty_state, ghost_btn, icon_btn, icons,
    muted_pill, search_bar, secondary_btn, section_heading, segmented_control, status_badge,
    status_pill, toggle_switch, tonal_card, tonal_tooltip, with_alpha,
};

use crate::{
    bridge::{
        AgentTargetInfo, ManagementBridge, ManagementCommand, ManagementSnapshot,
        ProviderFilterKind, ProviderHealthTone, ProviderSidebarItem, ProviderSortKind,
        ProviderWorkspaceSelection, RecommendedRouteGroupView, RouteGroupSidebarItem,
        RouteGroupSidebarMember, provider_matches_filter, provider_matches_search,
        route_group_matches_search, sort_provider_sidebar_items, wire_api_compact_label,
    },
    overlays::ConfirmModalState,
    providers::{
        ProvidersLocalState, health_tone_color, strategy_label, ws_bare_provider_mark_named,
    },
    shared::{
        STAGE_HORIZONTAL_PADDING, WORKBENCH_STAGE_MAX_WIDTH, agent_logo_cluster,
        catalog_card_frame, catalog_card_skeleton, toolbar_divider, workbench_section_header,
        workbench_toolbar_dock,
    },
};

fn filter_label(filter: ProviderFilterKind, locale: NshLocale) -> &'static str {
    match filter {
        ProviderFilterKind::All => locale.tr("All", "全部", "全部"),
        ProviderFilterKind::Enabled => locale.tr("Enabled", "已启用", "已啟用"),
        ProviderFilterKind::Disabled => locale.tr("Disabled", "已停用", "已停用"),
        ProviderFilterKind::NeedsKey => locale.tr("Needs a Key", "缺少密钥", "缺少金鑰"),
        ProviderFilterKind::Warning => locale.tr("Needs attention", "需处理", "需處理"),
        ProviderFilterKind::Shared => {
            locale.tr("Shared (2+ Agents)", "多 Agent 共享", "多 Agent 共用")
        }
        ProviderFilterKind::OneAgent => locale.tr("One Agent", "单个 Agent", "單個 Agent"),
    }
}

fn sort_label(sort: ProviderSortKind, locale: NshLocale) -> &'static str {
    match sort {
        ProviderSortKind::Name => locale.tr("Name", "名称", "名稱"),
        ProviderSortKind::RecentlyUpdated => locale.tr("Recently updated", "最近更新", "最近更新"),
        ProviderSortKind::MostAgents => locale.tr("Most Agents", "绑定最多", "綁定最多"),
        ProviderSortKind::Health => locale.tr("Health", "健康状态", "健康狀態"),
    }
}

/// Default-width entrypoint kept for callers without explicit viewport width.
pub fn render_sidebar(
    snap: ManagementSnapshot,
    local: ProvidersLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    render_sidebar_with_width(
        snap,
        local,
        confirm_modal,
        WORKBENCH_STAGE_MAX_WIDTH,
        theme,
        bridge,
    )
}

/// Full-canvas Providers, Route Groups & Gateway overview inside the centered
/// `1120px` stage.
pub fn render_sidebar_with_width(
    snap: ManagementSnapshot,
    local: ProvidersLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    workbench_width: f32,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let p = snap.providers_section.clone();
    let agents = snap.agents.clone();
    let busy = p.busy;

    let grid_inner_width =
        (workbench_width.min(WORKBENCH_STAGE_MAX_WIDTH) - STAGE_HORIZONTAL_PADDING * 2.0).max(0.0);
    let columns = card_grid_columns(grid_inner_width);

    let new_anchor = element_ref();
    let filter_anchor = element_ref();

    let query = local.search_query.get();
    let selecting = local.selecting_mode.get();
    let filter = local.provider_filter.get();
    let sort = local.provider_sort.get();
    let overview_view = local.overview_view.get();

    // Filter + sort providers (favorites always first)
    let mut visible_providers: Vec<ProviderSidebarItem> = p
        .providers
        .iter()
        .filter(|item| {
            provider_matches_search(item, &query) && provider_matches_filter(item, filter)
        })
        .cloned()
        .collect();
    sort_provider_sidebar_items(&mut visible_providers, sort);

    let visible_routes: Vec<RouteGroupSidebarItem> = p
        .route_groups
        .iter()
        .filter(|item| route_group_matches_search(item, &query))
        .cloned()
        .collect();

    // Flat keyboard navigation targets: [Gateway, ...providers, ...routes]
    let mut nav_targets: Vec<ProviderWorkspaceSelection> =
        vec![ProviderWorkspaceSelection::Gateway];
    if overview_view != 2 {
        for item in &visible_providers {
            nav_targets.push(ProviderWorkspaceSelection::Provider(item.id.clone()));
        }
    }
    if overview_view != 1 {
        for item in &visible_routes {
            nav_targets.push(ProviderWorkspaceSelection::RouteGroup(item.id.clone()));
        }
    }

    let total_providers = p.providers.len();
    let total_routes = p.route_groups.len();
    let summary = Some(locale.tr_fmt(
        "{p} providers · {r} route groups",
        "{p} 个供应商 · {r} 个路由组",
        "{p} 個供應商 · {r} 個路由組",
        &[
            ("p", total_providers.to_string()),
            ("r", total_routes.to_string()),
        ],
    ));

    // ── Header Actions: Batch select + Import + New menu ─────────────────
    let batch_btn = secondary_btn(
        if selecting {
            locale.tr("Done", "完成选择", "完成選取")
        } else {
            locale.tr("Manage", "批量管理", "批次管理")
        },
        Some(icons::check_circle()),
        false,
        selecting,
        30.0,
        theme,
        move || {
            let next = !local.selecting_mode.get_untracked();
            local.selecting_mode.set(next);
            if !next {
                local.selected_provider_ids.set(BTreeSet::new());
                local.selected_route_ids.set(BTreeSet::new());
            }
        },
    );

    let b_import_top = bridge.clone();
    let import_btn = secondary_btn(
        locale.tr("Import", "导入", "匯入"),
        Some(icons::import()),
        false,
        false,
        30.0,
        theme,
        move || b_import_top.send(ManagementCommand::ImportSharedProviders),
    );

    let new_hover = theme.accent_cta_hover_bg();
    let new_trigger = button()
        .element_ref(&new_anchor)
        .on_press(move || {
            local
                .new_menu_open
                .set(!local.new_menu_open.get_untracked());
        })
        .h(px(30.0))
        .px(px(12.0))
        .rounded(px(8.0))
        .bg(theme.accent_cta_bg())
        .border_1()
        .border_color(theme.accent_cta_border())
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .flex_shrink_0()
        .transition_all()
        .duration(120.0)
        .ease_out()
        .hover(move |s| s.bg(new_hover))
        .child(
            svg(icons::plus())
                .size(px(13.5))
                .text_color(theme.accent_cta_fg()),
        )
        .child(
            text(locale.tr("New", "新建", "新增"))
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.accent_cta_fg()),
        )
        .child(
            svg(icons::chevron_down())
                .size(px(12.0))
                .text_color(theme.accent_cta_fg()),
        );

    let b_new_prov = bridge.clone();
    let b_new_route = bridge.clone();
    let b_import = bridge.clone();
    let new_popover = dynamic(move || {
        if !local.new_menu_open.get() {
            return view().size(px(0.0)).into_element();
        }
        let b1 = b_new_prov.clone();
        let b2 = b_new_route.clone();
        let b3 = b_import.clone();
        let hover = theme.surface_hover;
        let menu_content = view()
            .flex_col()
            .gap(px(2.0))
            .child(menu_row(
                icons::sparkles(),
                locale.tr("New Provider", "新建供应商", "新增供應商"),
                hover,
                theme,
                move || {
                    local.new_menu_open.set(false);
                    local.create_step_two.set(false);
                    b1.send(ManagementCommand::OpenCreateProviderPage { preset_id: None });
                },
            ))
            .child(menu_row(
                icons::route(),
                locale.tr("New route group", "新建路由组", "新增路由組"),
                hover,
                theme,
                move || {
                    local.new_menu_open.set(false);
                    b2.send(ManagementCommand::OpenCreateRouteGroupPage);
                },
            ))
            .child(menu_row(
                icons::import(),
                locale.tr(
                    "Import existing configuration",
                    "导入已有配置",
                    "匯入既有設定",
                ),
                hover,
                theme,
                move || {
                    local.new_menu_open.set(false);
                    b3.send(ManagementCommand::ImportSharedProviders);
                },
            ))
            .into_element();

        anchored_menu_overlay(
            &new_anchor,
            216.0,
            theme,
            move || local.new_menu_open.set(false),
            menu_content,
        )
    });

    let header_row = workbench_section_header(
        locale.tr("Providers", "供应商", "供應商"),
        summary,
        vec![
            batch_btn,
            import_btn,
            view()
                .flex_row()
                .items_center()
                .child(new_trigger)
                .child(new_popover)
                .into_element(),
        ],
        theme,
    );

    // ── Compact Live Model Gateway Banner ────────────────────────────────
    let gw_tone = health_tone_color(p.gateway_state_tone, theme);
    let gw_url = p
        .gateway_base_url
        .clone()
        .unwrap_or_else(|| locale.tr("Not listening", "未监听", "未監聽").to_string());
    let gw_hover_bg = theme.card_hover_bg;
    let gw_hover_border = theme.card_hover_border;
    let b_gw = bridge.clone();
    let gateway_banner = button()
        .on_press(move || {
            local.detail_open.set(true);
            b_gw.send(ManagementCommand::SelectWorkspaceGateway);
        })
        .w_full()
        .px(px(16.0))
        .py(px(12.0))
        .rounded(px(12.0))
        .bg(theme.card_surface)
        .border_1()
        .border_color(theme.card_border)
        .cursor_pointer()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .transition_colors()
        .duration(120.0)
        .ease_out()
        .hover(move |s| s.bg(gw_hover_bg).border_color(gw_hover_border))
        .child(
            view()
                .flex_1()
                .min_w(px(240.0))
                .flex_row()
                .items_center()
                .gap(px(12.0))
                .child(
                    view()
                        .size(px(32.0))
                        .flex_shrink_0()
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .child(svg(icons::server()).size(px(24.0)).text_color(gw_tone)),
                )
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .overflow_hidden()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            view()
                                .w_full()
                                .min_w(px(0.0))
                                .overflow_hidden()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    text(p.gateway_display_name.clone())
                                        .flex_shrink(1.0)
                                        .min_w(px(0.0))
                                        .text_size(px(13.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.fg)
                                        .truncate(),
                                )
                                .child(status_pill(
                                    p.gateway_state_label.clone(),
                                    gw_tone,
                                    true,
                                    theme,
                                )),
                        )
                        .child(
                            text(gw_url)
                                .w_full()
                                .min_w(px(0.0))
                                .text_size(px(11.5))
                                .font_family(SharedString::from("monospace"))
                                .text_color(theme.fg_muted)
                                .truncate(),
                        ),
                ),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .flex_shrink_0()
                .child(
                    text(locale.tr("Gateway console", "网关控制台", "閘道主控台"))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg_secondary),
                )
                .child(
                    svg(icons::chevron_right())
                        .size(px(14.0))
                        .text_color(theme.fg_muted),
                ),
        );

    // ── Single-Row Filter, Sort & Search Dock ────────────────────────────
    let view_switcher = segmented_control(
        vec![
            SegmentItem::text(locale.tr("All", "全部", "全部")),
            SegmentItem::text(if total_providers > 0 {
                format!(
                    "{} {}",
                    locale.tr("Providers", "供应商", "供應商"),
                    total_providers
                )
            } else {
                locale.tr("Providers", "供应商", "供應商").to_string()
            }),
            SegmentItem::text(if total_routes > 0 {
                format!(
                    "{} {}",
                    locale.tr("Route groups", "路由组", "路由組"),
                    total_routes
                )
            } else {
                locale.tr("Route groups", "路由组", "路由組").to_string()
            }),
        ],
        overview_view,
        false,
        32.0,
        false,
        theme,
        move |idx| local.overview_view.set(idx),
    );

    let filter_active = filter != ProviderFilterKind::All || sort != ProviderSortKind::Name;
    let filter_btn_label = if filter != ProviderFilterKind::All {
        format!(
            "{} · {}",
            filter_label(filter, locale),
            sort_label(sort, locale)
        )
    } else if sort != ProviderSortKind::Name {
        format!(
            "{}: {}",
            locale.tr("Sort", "排序", "排序"),
            sort_label(sort, locale)
        )
    } else {
        locale
            .tr("Filter & Sort", "筛选与排序", "篩選與排序")
            .to_string()
    };

    let filter_bg: Hsla = if filter_active {
        theme.chip_active_bg()
    } else {
        theme.card_surface
    };
    let filter_border: Hsla = if filter_active {
        theme.chip_active_border()
    } else {
        theme.control_border
    };
    let filter_fg = if filter_active {
        theme.chip_active_fg()
    } else {
        theme.fg_secondary
    };
    let filter_hover = if filter_active {
        theme.chip_active_bg()
    } else {
        theme.card_hover_bg
    };

    let filter_trigger = button()
        .element_ref(&filter_anchor)
        .on_press(move || {
            local
                .filter_popover_open
                .set(!local.filter_popover_open.get_untracked());
        })
        .h(px(30.0))
        .px(px(10.0))
        .rounded(px(7.0))
        .bg(filter_bg)
        .border_1()
        .border_color(filter_border)
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .flex_shrink_0()
        .transition_colors()
        .duration(110.0)
        .ease_out()
        .hover(move |s| s.bg(filter_hover))
        .child(svg(icons::filter()).size(px(12.5)).text_color(filter_fg))
        .child(
            text(filter_btn_label)
                .text_size(px(12.0))
                .font_weight(if filter_active {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(filter_fg),
        );

    let filter_popover = dynamic(move || {
        if !local.filter_popover_open.get() {
            return view().size(px(0.0)).into_element();
        }
        let cur_filter = local.provider_filter.get();
        let cur_sort = local.provider_sort.get();
        let hover = theme.surface_hover;

        let mut panel = view().w(px(220.0)).flex_col().gap(px(4.0)).child(
            text(locale.tr("Filter", "筛选", "篩選"))
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg_muted)
                .px(px(6.0))
                .pt(px(2.0)),
        );
        for f in ProviderFilterKind::ALL {
            let active = f == cur_filter;
            panel = panel.child(check_menu_row(
                filter_label(f, locale),
                active,
                hover,
                theme,
                move || {
                    local.provider_filter.set(f);
                    local.filter_popover_open.set(false);
                },
            ));
        }

        panel = panel.child(
            text(locale.tr(
                "Sort (favorites first)",
                "排序（收藏置顶）",
                "排序（收藏置頂）",
            ))
            .text_size(px(10.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.fg_muted)
            .px(px(6.0))
            .pt(px(6.0)),
        );
        for s in ProviderSortKind::ALL {
            let active = s == cur_sort;
            panel = panel.child(check_menu_row(
                sort_label(s, locale),
                active,
                hover,
                theme,
                move || {
                    local.provider_sort.set(s);
                    local.filter_popover_open.set(false);
                },
            ));
        }

        anchored_menu_overlay(
            &filter_anchor,
            224.0,
            theme,
            move || local.filter_popover_open.set(false),
            panel.into_element(),
        )
    });

    let has_recs = !p.recommended_route_groups.is_empty();
    let drawer_open = local.recommendations_drawer_open.get();
    let rec_chip = has_recs.then(|| {
        let count = p.recommended_route_groups.len();
        secondary_btn(
            locale.tr_fmt(
                "Suggestions ({n})",
                "推荐路由 ({n})",
                "推薦路由 ({n})",
                &[("n", count.to_string())],
            ),
            Some(icons::sparkles()),
            false,
            drawer_open,
            30.0,
            theme,
            move || {
                local
                    .recommendations_drawer_open
                    .set(!local.recommendations_drawer_open.get_untracked());
            },
        )
    });

    let b_cat = bridge.clone();
    let cat_hover = theme.card_hover_bg;
    let cat_refreshing = p.catalog_footer.refreshing;
    let mut cat_icon = svg(icons::refresh())
        .size(px(12.0))
        .flex_shrink_0()
        .text_color(theme.fg_secondary);
    if cat_refreshing {
        cat_icon = cat_icon.animation(KeyframeAnimation::new(Keyframes::Spin).duration(1100.0));
    }
    let catalog_pill = view()
        .flex_shrink_0()
        .tooltip(tonal_tooltip(
            locale.tr(
                "Refresh models.dev catalog",
                "刷新 models.dev 模型目录",
                "重新整理 models.dev 模型目錄",
            ),
            theme,
        ))
        .child(
            button()
                .disabled(cat_refreshing)
                .on_press(move || b_cat.send(ManagementCommand::RefreshModelCatalog))
                .h(px(30.0))
                .px(px(10.0))
                .rounded(px(7.0))
                .bg(theme.card_surface)
                .border_1()
                .border_color(theme.card_border)
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .cursor_pointer()
                .transition_colors()
                .duration(110.0)
                .ease_out()
                .hover(move |s| s.bg(cat_hover))
                .child(cat_icon)
                .child(
                    text(p.catalog_footer.summary_label.clone())
                        .text_size(px(11.5))
                        .text_color(theme.fg_muted)
                        .truncate(),
                ),
        );

    let left_dock = view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(8.0))
        .child(view_switcher)
        .child(toolbar_divider(theme))
        .child(
            view()
                .flex_row()
                .items_center()
                .child(filter_trigger)
                .child(filter_popover),
        )
        .child(catalog_pill)
        .children(rec_chip)
        .into_element();

    let search_el = view().w(px(252.0)).flex_shrink_0().child(search_bar(
        local.search_query,
        locale.tr(
            "Search Providers, models, or routes",
            "搜索供应商、模型或路由组",
            "搜尋供應商、模型或路由組",
        ),
        false,
        32.0,
        theme,
        |_| {},
    ));

    let toolbar_dock = workbench_toolbar_dock(left_dock, search_el.into_element());

    // ── Optional Batch Action Strip ──────────────────────────────────────
    let batch_bar = if selecting {
        let vis_p_ids: Vec<String> = visible_providers.iter().map(|i| i.id.clone()).collect();
        let vis_r_ids: Vec<String> = visible_routes.iter().map(|i| i.id.clone()).collect();
        Some(render_batch_bar(
            vis_p_ids,
            vis_r_ids,
            local,
            confirm_modal,
            locale,
            theme,
            bridge.clone(),
        ))
    } else {
        None
    };

    // ── Optional Inline Recommended Route Groups Panel ───────────────────
    let rec_panel = if drawer_open && has_recs {
        Some(render_recommendations_panel(
            &p.recommended_route_groups,
            local,
            locale,
            theme,
            bridge.clone(),
        ))
    } else {
        None
    };

    // ── Providers Grid Section ───────────────────────────────────────────
    let show_providers = overview_view != 2;
    let providers_section = show_providers.then(|| {
        let filtered_count = visible_providers.len();
        let count_str = if filtered_count != total_providers {
            format!("{filtered_count}/{total_providers}")
        } else {
            total_providers.to_string()
        };

        let body: AnyElement = if p.loading && total_providers == 0 {
            let skeletons: Vec<AnyElement> =
                (0..6).map(|_| catalog_card_skeleton(theme)).collect();
            card_grid(skeletons, columns, 16.0).into_element()
        } else if total_providers == 0 {
            let b_add = bridge.clone();
            let b_imp = bridge.clone();
            empty_state(
                icons::server(),
                locale.tr("No Providers yet", "尚未添加供应商", "尚未新增供應商"),
                Some(
                    locale
                        .tr(
                            "Add a model vendor, relay, or local endpoint to share across Agents and route groups.",
                            "添加模型厂商、中转聚合或本地推理服务，供所有 Agent 与路由组复用。",
                            "新增模型廠商、中轉聚合或本機推論服務，供所有 Agent 與路由組重複使用。",
                        )
                        .to_string(),
                ),
                Some(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(accent_cta_btn(
                            locale.tr("New Provider", "新建供应商", "新增供應商"),
                            Some(icons::plus()),
                            false,
                            30.0,
                            theme,
                            move || {
                                local.create_step_two.set(false);
                                b_add.send(ManagementCommand::OpenCreateProviderPage {
                                    preset_id: None,
                                });
                            },
                        ))
                        .child(secondary_btn(
                            locale.tr("Import", "导入配置", "匯入設定"),
                            Some(icons::import()),
                            false,
                            false,
                            30.0,
                            theme,
                            move || b_imp.send(ManagementCommand::ImportSharedProviders),
                        ))
                        .into_element(),
                ),
                theme,
            )
        } else if visible_providers.is_empty() {
            empty_state(
                icons::server(),
                locale.tr("No matching Providers", "没有匹配的供应商", "沒有符合的供應商"),
                Some(
                    locale
                        .tr(
                            "Try clearing the search query or resetting the filter.",
                            "请尝试清空搜索词或重置筛选条件。",
                            "請嘗試清空搜尋詞或重設篩選條件。",
                        )
                        .to_string(),
                ),
                Some(secondary_btn(
                    locale.tr("Reset filters", "重置筛选", "重設篩選"),
                    None,
                    false,
                    false,
                    30.0,
                    theme,
                    move || {
                        local.search_query.set(String::new());
                        local.provider_filter.set(ProviderFilterKind::All);
                    },
                )),
                theme,
            )
        } else {
            let sel_map = local.selected_provider_ids.get();
            let cards: Vec<AnyElement> = visible_providers
                .iter()
                .map(|item| {
                    let checked = selecting.then(|| sel_map.contains(&item.id));
                    render_provider_overview_card(
                        item,
                        checked,
                        busy,
                        &agents,
                        local,
                        locale,
                        theme,
                        bridge.clone(),
                    )
                })
                .collect();
            card_grid(cards, columns, 16.0).into_element()
        };

        view()
            .w_full()
            .flex_col()
            .gap(px(12.0))
            .child(section_heading(
                locale.tr("Providers", "供应商", "供應商"),
                Some(count_str),
                None,
                None,
                theme,
            ))
            .child(body)
    });

    // ── Route Groups Grid Section ────────────────────────────────────────
    let show_routes = overview_view != 1;
    let routes_section = show_routes.then(|| {
        let filtered_count = visible_routes.len();
        let count_str = if filtered_count != total_routes {
            format!("{filtered_count}/{total_routes}")
        } else {
            total_routes.to_string()
        };

        let b_add_route = bridge.clone();
        let trailing_add = (total_routes > 0).then(|| {
            ghost_btn(
                locale.tr("New route group", "新建路由组", "新增路由組"),
                Some(icons::plus()),
                false,
                false,
                26.0,
                theme,
                move || b_add_route.send(ManagementCommand::OpenCreateRouteGroupPage),
            )
        });

        let body: AnyElement = if total_routes == 0 {
            let b_add = bridge.clone();
            empty_state(
                icons::route(),
                locale.tr("No route groups yet", "尚未创建路由组", "尚未建立路由組"),
                Some(
                    locale
                        .tr(
                            "Combine multiple Providers into ordered failover, round-robin, or lowest-latency model groups.",
                            "将多个供应商组合成故障转移、轮询或最低延迟路由组，由本地网关统一调度。",
                            "將多個供應商組合成容錯移轉、輪詢或最低延遲路由組，由本機閘道統一調度。",
                        )
                        .to_string(),
                ),
                Some(secondary_btn(
                    locale.tr("New route group", "新建路由组", "新增路由組"),
                    Some(icons::plus()),
                    false,
                    false,
                    30.0,
                    theme,
                    move || b_add.send(ManagementCommand::OpenCreateRouteGroupPage),
                )),
                theme,
            )
        } else if visible_routes.is_empty() {
            empty_state(
                icons::route(),
                locale.tr(
                    "No matching route groups",
                    "没有匹配的路由组",
                    "沒有符合的路由組",
                ),
                None,
                None,
                theme,
            )
        } else {
            let sel_routes = local.selected_route_ids.get();
            let cards: Vec<AnyElement> = visible_routes
                .iter()
                .map(|item| {
                    let checked = selecting.then(|| sel_routes.contains(&item.id));
                    render_route_overview_card(
                        item,
                        checked,
                        busy,
                        &agents,
                        local,
                        locale,
                        theme,
                        bridge.clone(),
                    )
                })
                .collect();
            card_grid(cards, columns, 16.0).into_element()
        };

        view()
            .w_full()
            .flex_col()
            .gap(px(12.0))
            .child(section_heading(
                locale.tr("Route groups", "路由组", "路由組"),
                Some(count_str),
                None,
                trailing_add,
                theme,
            ))
            .child(body)
    });

    // ── Stage Assembly with Keyboard Navigation ──────────────────────────
    let b_key = bridge;
    let stage = view()
        .w_full()
        .pt(px(22.0))
        .pb(px(48.0))
        .flex_col()
        .gap(px(18.0))
        .on_key_down(move |ev: &KeyEvent| {
            if nav_targets.is_empty() {
                return;
            }
            let max_idx = nav_targets.len().saturating_sub(1);
            let cur = local.sidebar_focus_index.get_untracked().min(max_idx);
            match ev.key.as_str() {
                "ArrowDown" => {
                    let next = (cur + 1).min(max_idx);
                    local.sidebar_focus_index.set(next);
                    dispatch_selection(&nav_targets[next], &b_key);
                }
                "ArrowUp" => {
                    let next = cur.saturating_sub(1);
                    local.sidebar_focus_index.set(next);
                    dispatch_selection(&nav_targets[next], &b_key);
                }
                "Home" => {
                    local.sidebar_focus_index.set(0);
                    dispatch_selection(&nav_targets[0], &b_key);
                }
                "End" => {
                    local.sidebar_focus_index.set(max_idx);
                    dispatch_selection(&nav_targets[max_idx], &b_key);
                }
                "Enter" => {
                    local.detail_open.set(true);
                    dispatch_selection(&nav_targets[cur], &b_key);
                }
                _ => {}
            }
        })
        .child(header_row)
        .child(gateway_banner)
        .child(toolbar_dock)
        .children(batch_bar)
        .children(rec_panel)
        .children(providers_section)
        .children(routes_section);

    scroll()
        .size_full()
        .min_h(px(0.0))
        .min_w(px(0.0))
        .child(centered_stage(
            WORKBENCH_STAGE_MAX_WIDTH,
            STAGE_HORIZONTAL_PADDING,
            stage,
        ))
        .into_element()
}

fn dispatch_selection(sel: &ProviderWorkspaceSelection, bridge: &ManagementBridge) {
    match sel {
        ProviderWorkspaceSelection::Gateway => {
            bridge.send(ManagementCommand::SelectWorkspaceGateway);
        }
        ProviderWorkspaceSelection::Provider(id) => {
            bridge.send(ManagementCommand::SelectWorkspaceProvider {
                profile_id: id.clone(),
            });
        }
        ProviderWorkspaceSelection::RouteGroup(id) => {
            bridge.send(ManagementCommand::SelectWorkspaceRouteGroup {
                route_id: id.clone(),
            });
        }
        _ => {}
    }
}

fn toggle_set_id(sig: Signal<BTreeSet<String>>, id: &str) {
    let mut next = sig.get_untracked();
    if !next.remove(id) {
        next.insert(id.to_string());
    }
    sig.set(next);
}

#[allow(clippy::too_many_arguments)]
fn render_provider_overview_card(
    item: &ProviderSidebarItem,
    checked: Option<bool>,
    busy: bool,
    agents: &[AgentTargetInfo],
    local: ProvidersLocalState,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let icon_tile = view()
        .size(px(34.0))
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .justify_center()
        .child(ws_bare_provider_mark_named(
            &item.brand_identity,
            &item.display_name,
            26.0,
            theme,
        ))
        .into_element();

    let title_badge = if item.needs_key {
        Some(
            status_badge(
                locale.tr("Needs key", "缺少密钥", "缺少金鑰"),
                theme.warning,
            )
            .into_element(),
        )
    } else if item.route_groups_only {
        Some(
            muted_pill(
                locale.tr("Routes only", "仅路由组", "僅路由組"),
                false,
                theme,
            )
            .into_element(),
        )
    } else {
        None
    };

    let top_trailing: Option<AnyElement> = if let Some(is_checked) = checked {
        let pid_box = item.id.clone();
        Some(tonal_checkbox(is_checked, theme, move || {
            toggle_set_id(local.selected_provider_ids, &pid_box);
        }))
    } else {
        let pid_fav = item.id.clone();
        let b_fav = bridge.clone();
        let is_fav = item.favorite;
        Some(
            view()
                .tooltip(tonal_tooltip(
                    if is_fav {
                        locale.tr("Unfavorite", "取消收藏", "取消收藏")
                    } else {
                        locale.tr("Favorite", "收藏置顶", "收藏置頂")
                    },
                    theme,
                ))
                .child(icon_btn(
                    if is_fav {
                        icons::star_filled()
                    } else {
                        icons::star()
                    },
                    24.0,
                    12.5,
                    if is_fav {
                        theme.warning
                    } else {
                        with_alpha(theme.fg_muted, 0.70)
                    },
                    busy,
                    theme,
                    move || {
                        b_fav.send(ManagementCommand::ToggleProviderFavorite {
                            profile_id: pid_fav.clone(),
                        });
                    },
                ))
                .into_element(),
        )
    };

    let subtitle = format_provider_card_subtitle(item);
    let models_label = locale.tr_fmt(
        "{n} models",
        "{n} 个模型",
        "{n} 個模型",
        &[("n", item.model_ids.len().to_string())],
    );

    let model_row: AnyElement =
        if let Some((primary_model, extra)) = provider_primary_model_preview(item) {
            let mut row = view()
                .w_full()
                .min_w(px(0.0))
                .min_h(px(21.0))
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(card_meta_tag(primary_model, true, !item.enabled, theme));
            if extra > 0 {
                row = row.child(
                    text(format!("{extra}+"))
                        .flex_shrink_0()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .tabular_nums()
                        .text_color(theme.fg_muted),
                );
            }
            if !item.model_ids.is_empty() {
                row = row.tooltip(tonal_tooltip(
                    provider_models_tooltip(&item.model_ids, locale),
                    theme,
                ));
            }
            row.into_element()
        } else {
            view()
                .w_full()
                .min_w(px(0.0))
                .min_h(px(21.0))
                .flex_row()
                .items_center()
                .child(
                    text(locale.tr("No models configured", "未配置模型", "未設定模型"))
                        .text_size(px(11.5))
                        .text_color(with_alpha(theme.fg_muted, 0.80))
                        .truncate(),
                )
                .into_element()
        };

    let mut meta_line = view()
        .w_full()
        .min_w(px(0.0))
        .min_h(px(17.0))
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(
            text(models_label)
                .text_size(px(11.5))
                .tabular_nums()
                .text_color(theme.fg_muted)
                .flex_shrink_0(),
        );

    if !item.needs_key && !item.key_names.is_empty() {
        let keys_label = locale.tr_fmt(
            "{n} keys",
            "{n} 密钥",
            "{n} 金鑰",
            &[("n", item.key_names.len().to_string())],
        );
        meta_line = meta_line.child(card_meta_sep(theme)).child(
            text(keys_label)
                .text_size(px(11.5))
                .tabular_nums()
                .text_color(theme.fg_muted)
                .flex_shrink_0(),
        );
    }

    let status_el: AnyElement = if !item.enabled {
        text(locale.tr("Disabled", "已停用", "已停用"))
            .flex_shrink(1.0)
            .min_w(px(0.0))
            .text_size(px(11.5))
            .text_color(theme.fg_muted)
            .truncate()
            .into_element()
    } else if matches!(
        item.health_tone,
        ProviderHealthTone::Pass | ProviderHealthTone::Warn | ProviderHealthTone::Fail
    ) && !item.health_label.is_empty()
    {
        let dot_color = health_tone_color(item.health_tone, theme);
        let text_color = match item.health_tone {
            ProviderHealthTone::Pass => theme.fg_secondary,
            ProviderHealthTone::Warn | ProviderHealthTone::Fail => dot_color,
            _ => theme.fg_muted,
        };
        view()
            .flex_shrink(1.0)
            .min_w(px(0.0))
            .flex_row()
            .items_center()
            .gap(px(5.0))
            .child(
                view()
                    .size(px(6.0))
                    .rounded_full()
                    .flex_shrink_0()
                    .bg(dot_color),
            )
            .child(
                text(item.health_label.clone())
                    .flex_shrink(1.0)
                    .min_w(px(0.0))
                    .text_size(px(11.5))
                    .text_color(text_color)
                    .truncate(),
            )
            .into_element()
    } else {
        let label = if !item.health_label.is_empty() {
            item.health_label.clone()
        } else {
            locale.tr("Unchecked", "未检测", "未檢測").to_string()
        };
        text(label)
            .flex_shrink(1.0)
            .min_w(px(0.0))
            .text_size(px(11.5))
            .text_color(with_alpha(theme.fg_muted, 0.80))
            .truncate()
            .into_element()
    };

    meta_line = meta_line.child(card_meta_sep(theme)).child(status_el);

    let body = view()
        .w_full()
        .min_w(px(0.0))
        .min_h(px(44.0))
        .flex_col()
        .gap(px(6.0))
        .child(model_row)
        .child(meta_line);

    let footer_meta = if !item.bound_agent_ids.is_empty() {
        agent_logo_cluster(&item.bound_agent_ids, agents, theme)
    } else {
        text(locale.tr("No agents bound", "未绑定 Agent", "未綁定 Agent"))
            .text_size(px(11.5))
            .text_color(with_alpha(theme.fg_muted, 0.78))
            .truncate()
            .into_element()
    };

    let trailing_action: AnyElement = if checked.is_some() {
        view().size(px(0.0)).into_element()
    } else {
        let pid_toggle = item.id.clone();
        let next_en = !item.enabled;
        let b_toggle = bridge.clone();
        toggle_switch(item.enabled, busy, theme, move || {
            b_toggle.send(ManagementCommand::SetSharedProviderEnabled {
                profile_id: pid_toggle.clone(),
                enabled: next_en,
            });
        })
    };

    let pid_open = item.id.clone();
    let pid_sel = item.id.clone();
    catalog_card_frame(
        icon_tile,
        item.display_name.clone(),
        title_badge,
        Some(subtitle),
        top_trailing,
        body.into_element(),
        footer_meta,
        trailing_action,
        theme,
        move || {
            if local.selecting_mode.get_untracked() {
                toggle_set_id(local.selected_provider_ids, &pid_sel);
            } else {
                local.detail_open.set(true);
                bridge.send(ManagementCommand::SelectWorkspaceProvider {
                    profile_id: pid_open.clone(),
                });
            }
        },
    )
}

#[allow(clippy::too_many_arguments)]
fn render_route_overview_card(
    item: &RouteGroupSidebarItem,
    checked: Option<bool>,
    busy: bool,
    agents: &[AgentTargetInfo],
    local: ProvidersLocalState,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let icon_accent = if item.enabled {
        theme.info
    } else {
        theme.fg_muted
    };
    let icon_tile = view()
        .size(px(34.0))
        .rounded(px(8.0))
        .bg(with_alpha(icon_accent, 0.12))
        .border_1()
        .border_color(with_alpha(icon_accent, 0.22))
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .justify_center()
        .child(svg(icons::route()).size(px(18.0)).text_color(icon_accent))
        .into_element();

    let title_badge = if item.hidden {
        Some(muted_pill(locale.tr("Hidden", "已隐藏", "已隱藏"), false, theme).into_element())
    } else if item.enabled && item.total_member_count > 0 && item.enabled_member_count == 0 {
        Some(
            status_badge(
                locale.tr("No active members", "无可用成员", "無可用成員"),
                theme.warning,
            )
            .into_element(),
        )
    } else {
        None
    };

    let top_trailing = checked.map(|is_checked| {
        let rid_box = item.id.clone();
        tonal_checkbox(is_checked, theme, move || {
            toggle_set_id(local.selected_route_ids, &rid_box);
        })
    });

    let strategy_text = strategy_label(item.strategy, locale);
    let distinct_virtual_model = item
        .agent_model_id
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty() && *m != item.display_name.trim());
    let subtitle = distinct_virtual_model
        .map(str::to_string)
        .unwrap_or_else(|| strategy_text.to_string());

    let (member_pills, member_extra) = route_member_preview_labels(&item.members);
    let chain_sep = if item.strategy == RouteStrategy::Ordered {
        "→"
    } else {
        "·"
    };
    let members_row: AnyElement = if !member_pills.is_empty() {
        let mut row = view()
            .w_full()
            .min_w(px(0.0))
            .min_h(px(21.0))
            .flex_row()
            .items_center()
            .gap(px(5.0));
        for (idx, (label, member_enabled)) in member_pills.into_iter().enumerate() {
            if idx > 0 {
                row = row.child(
                    text(chain_sep)
                        .flex_shrink_0()
                        .text_size(px(11.0))
                        .text_color(with_alpha(theme.fg_muted, 0.72)),
                );
            }
            row = row.child(card_meta_tag(
                label,
                false,
                !item.enabled || !member_enabled,
                theme,
            ));
        }
        if member_extra > 0 {
            row = row.child(
                text(format!("{member_extra}+"))
                    .flex_shrink_0()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .tabular_nums()
                    .text_color(theme.fg_muted),
            );
        }
        row.tooltip(tonal_tooltip(
            route_members_tooltip(&item.members, locale),
            theme,
        ))
        .into_element()
    } else {
        view()
            .w_full()
            .min_w(px(0.0))
            .min_h(px(21.0))
            .flex_row()
            .items_center()
            .child(
                text(locale.tr("No upstream members", "未配置上游成员", "未設定上游成員"))
                    .text_size(px(11.5))
                    .text_color(with_alpha(theme.fg_muted, 0.80))
                    .truncate(),
            )
            .into_element()
    };

    let (dot_color, capacity_text) = if !item.enabled {
        (
            theme.fg_muted,
            locale.tr_fmt(
                "Disabled · {enabled}/{total} members",
                "已停用 · {enabled}/{total} 成员",
                "已停用 · {enabled}/{total} 成員",
                &[
                    ("enabled", item.enabled_member_count.to_string()),
                    ("total", item.total_member_count.to_string()),
                ],
            ),
        )
    } else if item.total_member_count == 0 {
        (
            theme.fg_muted,
            locale.tr("0 members", "0 个成员", "0 個成員").to_string(),
        )
    } else if item.enabled_member_count == 0 {
        (
            theme.warning,
            locale.tr_fmt(
                "0/{total} active",
                "0/{total} 成员可用",
                "0/{total} 成員可用",
                &[("total", item.total_member_count.to_string())],
            ),
        )
    } else if item.enabled_member_count < item.total_member_count {
        (
            theme.warning,
            locale.tr_fmt(
                "{enabled}/{total} active",
                "{enabled}/{total} 成员可用",
                "{enabled}/{total} 成員可用",
                &[
                    ("enabled", item.enabled_member_count.to_string()),
                    ("total", item.total_member_count.to_string()),
                ],
            ),
        )
    } else {
        (
            theme.success,
            locale.tr_fmt(
                "{enabled}/{total} active",
                "{enabled}/{total} 成员可用",
                "{enabled}/{total} 成員可用",
                &[
                    ("enabled", item.enabled_member_count.to_string()),
                    ("total", item.total_member_count.to_string()),
                ],
            ),
        )
    };

    let mut meta_line = view()
        .w_full()
        .min_w(px(0.0))
        .min_h(px(17.0))
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .flex_shrink_0()
                .child(
                    view()
                        .size(px(6.0))
                        .rounded_full()
                        .flex_shrink_0()
                        .bg(dot_color),
                )
                .child(
                    text(capacity_text)
                        .text_size(px(11.5))
                        .tabular_nums()
                        .text_color(if item.enabled {
                            theme.fg_secondary
                        } else {
                            theme.fg_muted
                        }),
                ),
        );

    if distinct_virtual_model.is_some() {
        meta_line = meta_line.child(card_meta_sep(theme)).child(
            text(strategy_text)
                .text_size(px(11.5))
                .text_color(theme.fg_muted)
                .flex_shrink_0(),
        );
    }

    if item.rule_count > 0 {
        let rules_label = locale.tr_fmt(
            "{n} rules",
            "{n} 条规则",
            "{n} 條規則",
            &[("n", item.rule_count.to_string())],
        );
        meta_line = meta_line.child(card_meta_sep(theme)).child(
            text(rules_label)
                .text_size(px(11.5))
                .tabular_nums()
                .text_color(theme.fg_muted)
                .flex_shrink_0(),
        );
    }

    let body = view()
        .w_full()
        .min_w(px(0.0))
        .min_h(px(44.0))
        .flex_col()
        .gap(px(6.0))
        .child(members_row)
        .child(meta_line);

    let footer_meta = if !item.bound_agent_ids.is_empty() {
        agent_logo_cluster(&item.bound_agent_ids, agents, theme)
    } else {
        text(locale.tr("No agents bound", "未绑定 Agent", "未綁定 Agent"))
            .text_size(px(11.5))
            .text_color(with_alpha(theme.fg_muted, 0.78))
            .truncate()
            .into_element()
    };

    let trailing_action: AnyElement = if checked.is_some() {
        view().size(px(0.0)).into_element()
    } else {
        let rid_toggle = item.id.clone();
        let next_en = !item.enabled;
        let b_toggle = bridge.clone();
        toggle_switch(item.enabled, busy, theme, move || {
            b_toggle.send(ManagementCommand::SetRouteGroupEnabled {
                route_id: rid_toggle.clone(),
                enabled: next_en,
            });
        })
    };

    let rid_open = item.id.clone();
    let rid_sel = item.id.clone();
    catalog_card_frame(
        icon_tile,
        item.display_name.clone(),
        title_badge,
        Some(subtitle),
        top_trailing,
        body.into_element(),
        footer_meta,
        trailing_action,
        theme,
        move || {
            if local.selecting_mode.get_untracked() {
                toggle_set_id(local.selected_route_ids, &rid_sel);
            } else {
                local.detail_open.set(true);
                bridge.send(ManagementCommand::SelectWorkspaceRouteGroup {
                    route_id: rid_open.clone(),
                });
            }
        },
    )
}

fn card_meta_tag(label: impl Into<String>, monospace: bool, dimmed: bool, theme: NshTheme) -> View {
    let mut t = text(label.into())
        .min_w(px(0.0))
        .flex_shrink(1.0)
        .text_size(px(11.0))
        .line_height(px(15.0))
        .text_color(if dimmed {
            with_alpha(theme.fg_muted, 0.78)
        } else {
            theme.fg_secondary
        })
        .truncate();
    if monospace {
        t = t.font_family(SharedString::from("monospace"));
    }
    view()
        .min_w(px(0.0))
        .flex_shrink(1.0)
        .px(px(6.0))
        .py(px(2.0))
        .rounded(px(5.0))
        .bg(theme.tile_surface)
        .border_1()
        .border_color(with_alpha(theme.tile_border, 0.85))
        .overflow_hidden()
        .child(t)
}

fn card_meta_sep(theme: NshTheme) -> AnyElement {
    text("·")
        .flex_shrink_0()
        .text_size(px(11.5))
        .text_color(with_alpha(theme.fg_muted, 0.55))
        .into_element()
}

pub(crate) fn format_provider_card_subtitle(item: &ProviderSidebarItem) -> String {
    let host = compact_endpoint_host(&item.endpoint_url);
    match item.wire_api {
        Some(wire) if host == "—" => wire_api_compact_label(wire).to_string(),
        Some(wire) => format!("{host} · {}", wire_api_compact_label(wire)),
        None => host,
    }
}

pub(crate) fn provider_primary_model_preview(item: &ProviderSidebarItem) -> Option<(&str, usize)> {
    let primary = item
        .primary_model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            item.model_ids
                .first()
                .map(String::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })?;
    let extra = item.model_ids.len().saturating_sub(1);
    Some((primary, extra))
}

fn provider_models_tooltip(model_ids: &[String], locale: NshLocale) -> String {
    const MAX_TIP_MODELS: usize = 8;
    let shown: Vec<&str> = model_ids
        .iter()
        .take(MAX_TIP_MODELS)
        .map(String::as_str)
        .collect();
    if model_ids.len() > MAX_TIP_MODELS {
        let extra = model_ids.len() - MAX_TIP_MODELS;
        format!(
            "{} · {}",
            shown.join(", "),
            locale.tr_fmt(
                "{n} more",
                "另有 {n} 个",
                "另有 {n} 個",
                &[("n", extra.to_string())],
            )
        )
    } else {
        shown.join(", ")
    }
}

pub(crate) fn route_member_preview_labels(
    members: &[RouteGroupSidebarMember],
) -> (Vec<(String, bool)>, usize) {
    if members.is_empty() {
        return (Vec::new(), 0);
    }
    if members.len() == 1 {
        let m = &members[0];
        let label = if m.model_id.trim().is_empty() {
            m.provider_name.clone()
        } else {
            format!("{} / {}", m.provider_name, m.model_id)
        };
        return (vec![(label, m.enabled)], 0);
    }

    let visible = &members[..members.len().min(2)];
    let distinct_providers = visible.len() == 2
        && !visible[0].provider_name.trim().is_empty()
        && visible[0].provider_name != visible[1].provider_name;

    let labels = visible
        .iter()
        .map(|m| {
            let label = if distinct_providers || m.model_id.trim().is_empty() {
                m.provider_name.clone()
            } else {
                format!("{} / {}", m.provider_name, m.model_id)
            };
            (label, m.enabled)
        })
        .collect();

    (labels, members.len().saturating_sub(2))
}

fn route_members_tooltip(members: &[RouteGroupSidebarMember], locale: NshLocale) -> String {
    members
        .iter()
        .enumerate()
        .map(|(idx, m)| {
            let base = if m.model_id.trim().is_empty() {
                format!("{}. {}", idx + 1, m.provider_name)
            } else {
                format!("{}. {} / {}", idx + 1, m.provider_name, m.model_id)
            };
            if m.enabled {
                base
            } else {
                format!("{base} ({})", locale.tr("disabled", "已停用", "已停用"))
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn compact_endpoint_host(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
    {
        rest.split(['/', '?', '#'])
            .next()
            .filter(|h| !h.is_empty())
            .unwrap_or(trimmed)
            .to_string()
    } else if trimmed.is_empty() {
        "—".to_string()
    } else {
        trimmed.to_string()
    }
}

fn render_batch_bar(
    visible_provider_ids: Vec<String>,
    visible_route_ids: Vec<String>,
    local: ProvidersLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let sel_p = local.selected_provider_ids.get();
    let sel_r = local.selected_route_ids.get();
    let selected_count = sel_p.len() + sel_r.len();

    let all_selected = (!visible_provider_ids.is_empty() || !visible_route_ids.is_empty())
        && visible_provider_ids.iter().all(|id| sel_p.contains(id))
        && visible_route_ids.iter().all(|id| sel_r.contains(id));

    let p_vec: Vec<String> = sel_p.iter().cloned().collect();
    let r_vec: Vec<String> = sel_r.iter().cloned().collect();

    let b_en = bridge.clone();
    let p_en = p_vec.clone();
    let r_en = r_vec.clone();

    let b_dis = bridge;
    let p_dis = p_vec.clone();
    let r_dis = r_vec.clone();

    let p_del = p_vec;
    let r_del = r_vec;

    tonal_card(theme)
        .px(px(14.0))
        .py(px(10.0))
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .child(
                    text(locale.tr_fmt(
                        "{n} selected",
                        "已选 {n} 项",
                        "已選 {n} 項",
                        &[("n", selected_count.to_string())],
                    ))
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .tabular_nums()
                    .text_color(theme.fg),
                )
                .child(ghost_btn(
                    if all_selected {
                        locale.tr("Clear all", "取消全选", "取消全選")
                    } else {
                        locale.tr("Select all", "全选", "全選")
                    },
                    None,
                    all_selected,
                    false,
                    26.0,
                    theme,
                    move || {
                        if all_selected {
                            local.selected_provider_ids.set(BTreeSet::new());
                            local.selected_route_ids.set(BTreeSet::new());
                        } else {
                            local
                                .selected_provider_ids
                                .set(visible_provider_ids.iter().cloned().collect());
                            local
                                .selected_route_ids
                                .set(visible_route_ids.iter().cloned().collect());
                        }
                    },
                )),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .flex_wrap()
                .gap(px(6.0))
                .child(secondary_btn(
                    locale.tr("Enable", "启用", "啟用"),
                    None,
                    selected_count == 0,
                    true,
                    26.0,
                    theme,
                    move || {
                        b_en.send(ManagementCommand::BatchSetWorkspaceEnabled {
                            provider_ids: p_en.clone(),
                            route_ids: r_en.clone(),
                            enabled: true,
                        });
                    },
                ))
                .child(secondary_btn(
                    locale.tr("Disable", "停用", "停用"),
                    None,
                    selected_count == 0,
                    true,
                    26.0,
                    theme,
                    move || {
                        b_dis.send(ManagementCommand::BatchSetWorkspaceEnabled {
                            provider_ids: p_dis.clone(),
                            route_ids: r_dis.clone(),
                            enabled: false,
                        });
                    },
                ))
                .child(danger_btn(
                    locale.tr("Delete", "删除", "刪除"),
                    None,
                    false,
                    selected_count == 0,
                    26.0,
                    theme,
                    move || {
                        confirm_modal.set(Some(ConfirmModalState::BatchDeleteWorkspaceRecords {
                            provider_ids: p_del.clone(),
                            route_ids: r_del.clone(),
                        }));
                    },
                )),
        )
        .into_element()
}

fn render_recommendations_panel(
    recs: &[RecommendedRouteGroupView],
    local: ProvidersLocalState,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let b_dismiss = bridge.clone();
    let header = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(7.0))
                .child(svg(icons::sparkles()).size(px(14.0)).text_color(theme.info))
                .child(
                    text(locale.tr("Suggested route groups", "推荐的路由组", "推薦的路由組"))
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg),
                ),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .child(ghost_btn(
                    locale.tr("Dismiss", "不再提示", "不再提示"),
                    None,
                    false,
                    false,
                    26.0,
                    theme,
                    move || {
                        local.recommendations_drawer_open.set(false);
                        b_dismiss.send(ManagementCommand::DismissRecommendedRouteGroups);
                    },
                ))
                .child(icon_btn(
                    icons::x_mark(),
                    26.0,
                    12.5,
                    theme.fg_muted,
                    false,
                    theme,
                    move || local.recommendations_drawer_open.set(false),
                )),
        );

    let mut rows = view().w_full().flex_col().gap(px(8.0));
    for rec in recs {
        let key = rec.key.clone();
        let b_create = bridge.clone();
        rows = rows.child(
            view()
                .w_full()
                .px(px(14.0))
                .py(px(11.0))
                .rounded(px(9.0))
                .bg(theme.tile_surface)
                .border_1()
                .border_color(theme.tile_border)
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(12.0))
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
                                .gap(px(8.0))
                                .child(
                                    text(rec.display_name.clone())
                                        .flex_shrink(1.0)
                                        .min_w(px(0.0))
                                        .text_size(px(13.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.fg)
                                        .truncate(),
                                )
                                .child(muted_pill(
                                    strategy_label(rec.strategy, locale),
                                    false,
                                    theme,
                                )),
                        )
                        .child(
                            text(rec.reason.clone())
                                .w_full()
                                .min_w(px(0.0))
                                .text_size(px(11.5))
                                .text_color(theme.fg_muted),
                        )
                        .child(
                            text(rec.member_summaries.join(" → "))
                                .w_full()
                                .min_w(px(0.0))
                                .text_size(px(11.0))
                                .font_family(SharedString::from("monospace"))
                                .text_color(theme.fg_secondary)
                                .truncate(),
                        ),
                )
                .child(accent_cta_btn(
                    locale.tr("Create", "一键创建", "一鍵建立"),
                    Some(icons::plus()),
                    false,
                    28.0,
                    theme,
                    move || {
                        b_create.send(ManagementCommand::CreateRecommendedRouteGroup {
                            key: key.clone(),
                        });
                    },
                )),
        );
    }

    tonal_card(theme)
        .p(px(15.0))
        .gap(px(12.0))
        .child(header)
        .child(rows)
        .into_element()
}

fn tonal_checkbox(checked: bool, theme: NshTheme, on_press: impl Fn() + 'static) -> AnyElement {
    let bg = if checked {
        theme.info
    } else {
        theme.segmented_track(false)
    };
    let mut box_btn = button()
        .on_press(on_press)
        .size(px(17.0))
        .rounded(px(5.0))
        .bg(bg)
        .border_1()
        .border_color(if checked {
            theme.info
        } else {
            theme.control_border
        })
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .justify_center();
    if checked {
        box_btn = box_btn.child(
            svg(icons::check())
                .size(px(11.0))
                .text_color(vibex_nsh_ui::contrast_fg(theme.info)),
        );
    }
    box_btn.into_element()
}

fn menu_row(
    icon: nsh_core::element::ImageSrc,
    label: &'static str,
    hover: Hsla,
    theme: NshTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    button()
        .on_press(on_press)
        .w_full()
        .h(px(30.0))
        .px(px(8.0))
        .rounded(px(7.0))
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .transition_colors()
        .duration(90.0)
        .ease_out()
        .hover(move |s| s.bg(hover))
        .child(svg(icon).size(px(13.0)).text_color(theme.fg_secondary))
        .child(
            text(label)
                .text_size(px(12.0))
                .text_color(theme.fg)
                .truncate(),
        )
        .into_element()
}

fn check_menu_row(
    label: &'static str,
    active: bool,
    hover: Hsla,
    theme: NshTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let mut row = button()
        .on_press(on_press)
        .w_full()
        .h(px(28.0))
        .px(px(8.0))
        .rounded(px(6.0))
        .bg(if active {
            theme.surface_active
        } else {
            rgba(0x00000000).into()
        })
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .transition_colors()
        .duration(90.0)
        .ease_out()
        .hover(move |s| s.bg(hover))
        .child(
            text(label)
                .text_size(px(11.5))
                .font_weight(if active {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(theme.fg)
                .truncate(),
        );
    if active {
        row = row.child(svg(icons::check()).size(px(12.0)).text_color(theme.info));
    }
    row.into_element()
}
