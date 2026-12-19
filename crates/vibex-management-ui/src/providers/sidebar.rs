//! Providers & Gateway master sidebar column with three-tier surfaces and
//! soft 1px hairlines: Search, multi-select batch bar, `New` popover, pinned
//! Gateway card, foldable Providers (with 7 filters, 4 sorts, favorites-first,
//! trailing up-to-5 agent marks), foldable Route groups, `models.dev` catalog
//! footer, and resizable Recommended Route Groups bottom drawer.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use nsh_base::button;
use nsh_core::prelude::*;
use vibex_nsh_ui::{
    NshLocale, NshTheme, anchored_menu_overlay, danger_btn, ghost_btn, icon_btn, icons, mix_hsla,
    muted_pill, primary_btn, search_bar, secondary_btn, spinning_icon_btn, status_pill,
    tonal_tooltip, with_alpha,
};

use crate::{
    bridge::{
        AgentTargetInfo, MAX_SIDEBAR_AGENT_LOGOS, ManagementBridge, ManagementCommand,
        ManagementSnapshot, ProviderFilterKind, ProviderSortKind, ProviderWorkspaceSelection,
        RecommendedRouteGroupView, provider_matches_filter, provider_matches_search,
        route_group_matches_search, sort_provider_sidebar_items,
    },
    overlays::ConfirmModalState,
    providers::{ProvidersLocalState, health_tone_color, strategy_label, ws_bare_provider_mark},
};

const DRAWER_MIN_HEIGHT: f32 = 148.0;
const DRAWER_DEFAULT_HEIGHT: f32 = 260.0;
const DRAWER_MAX_HEIGHT: f32 = 440.0;
const DRAWER_CLOSE_THRESHOLD: f32 = 172.0;
const DRAWER_KEY_STEP: f32 = 24.0;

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

pub fn render_sidebar(
    snap: ManagementSnapshot,
    local: ProvidersLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let p = snap.providers_section.clone();
    let agents = snap.agents.clone();

    let new_anchor = element_ref();
    let filter_anchor = element_ref();

    let query = local.search_query.get();
    let selecting = local.selecting_mode.get();
    let filter = local.provider_filter.get();
    let sort = local.provider_sort.get();
    let providers_folded = local.providers_folded.get();
    let routes_folded = local.routes_folded.get();

    // Filter + sort providers (favorites always first)
    let mut visible_providers: Vec<_> = p
        .providers
        .iter()
        .filter(|item| {
            provider_matches_search(item, &query) && provider_matches_filter(item, filter)
        })
        .cloned()
        .collect();
    sort_provider_sidebar_items(&mut visible_providers, sort);

    let visible_routes: Vec<_> = p
        .route_groups
        .iter()
        .filter(|item| route_group_matches_search(item, &query))
        .cloned()
        .collect();

    // Build flat keyboard navigation target list: [Gateway, ...providers, ...routes]
    let mut nav_targets: Vec<ProviderWorkspaceSelection> =
        vec![ProviderWorkspaceSelection::Gateway];
    if !providers_folded {
        for item in &visible_providers {
            nav_targets.push(ProviderWorkspaceSelection::Provider(item.id.clone()));
        }
    }
    if !routes_folded {
        for item in &visible_routes {
            nav_targets.push(ProviderWorkspaceSelection::RouteGroup(item.id.clone()));
        }
    }

    // ── Top Toolbar: Search + Multi-select toggle + New menu ─────────────
    let search_el = search_bar(
        local.search_query,
        locale.tr(
            "Search Providers, models, or routes",
            "搜索供应商、模型或路由组",
            "搜尋供應商、模型或路由組",
        ),
        false,
        30.0,
        theme,
        |_| {},
    );

    let multi_btn = icon_btn(
        icons::check_circle(),
        30.0,
        14.0,
        if selecting {
            theme.primary
        } else {
            theme.fg_secondary
        },
        false,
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

    let new_trigger = button()
        .element_ref(&new_anchor)
        .on_press(move || {
            local
                .new_menu_open
                .set(!local.new_menu_open.get_untracked());
        })
        .h(px(30.0))
        .px(px(9.0))
        .rounded(px(8.0))
        .bg(theme.primary)
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .flex_shrink_0()
        .transition_all()
        .duration(120.0)
        .ease_out()
        .child(
            svg(icons::plus())
                .size(px(13.0))
                .text_color(vibex_nsh_ui::contrast_fg(theme.primary)),
        )
        .child(
            text(locale.tr("New", "新建", "新增"))
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(vibex_nsh_ui::contrast_fg(theme.primary)),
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
                locale.tr("Provider", "供应商", "供應商"),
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
                locale.tr("Route group", "路由组", "路由組"),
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
            210.0,
            theme,
            move || local.new_menu_open.set(false),
            menu_content,
        )
    });

    let top_bar = view()
        .w_full()
        .flex_shrink_0()
        .px(px(12.0))
        .pt(px(12.0))
        .pb(px(8.0))
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(view().flex_1().min_w(px(0.0)).child(search_el))
        .child(
            view()
                .tooltip(tonal_tooltip(
                    locale.tr("Batch select", "批量选择", "批次選取"),
                    theme,
                ))
                .child(multi_btn),
        )
        .child(new_trigger)
        .child(new_popover);

    // ── Batch Action Bar (when selecting) ────────────────────────────────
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

    // ── Pinned Gateway Card ──────────────────────────────────────────────
    let gw_selected = matches!(p.selection, ProviderWorkspaceSelection::Gateway);
    let gw_tone = health_tone_color(p.gateway_state_tone, theme);
    let gw_url = p
        .gateway_base_url
        .clone()
        .unwrap_or_else(|| locale.tr("Not listening", "未监听", "未監聽").to_string());
    let gw_bg = if gw_selected {
        with_alpha(theme.primary, if theme.dark { 0.18 } else { 0.10 })
    } else {
        theme.card_surface
    };
    let gw_hover = if gw_selected {
        with_alpha(theme.primary, if theme.dark { 0.24 } else { 0.15 })
    } else {
        theme.card_hover_bg
    };
    let gw_border = if gw_selected {
        with_alpha(theme.primary, if theme.dark { 0.46 } else { 0.36 })
    } else {
        theme.card_border
    };
    let gw_hover_border = if gw_selected {
        with_alpha(theme.primary, if theme.dark { 0.60 } else { 0.48 })
    } else {
        theme.card_hover_border
    };
    let b_gw = bridge.clone();
    let gateway_card = button()
        .on_press(move || b_gw.send(ManagementCommand::SelectWorkspaceGateway))
        .w_full()
        .p(px(10.0))
        .rounded(px(10.0))
        .bg(gw_bg)
        .border_1()
        .border_color(gw_border)
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .transition_colors()
        .duration(110.0)
        .ease_out()
        .hover(move |s| s.bg(gw_hover).border_color(gw_hover_border))
        .child(
            view()
                .size(px(30.0))
                .rounded(px(8.0))
                .bg(theme.tile_surface)
                .border_1()
                .border_color(theme.tile_border)
                .flex_shrink_0()
                .flex_row()
                .items_center()
                .justify_center()
                .child(
                    svg(icons::server())
                        .size(px(15.0))
                        .text_color(if gw_selected { theme.primary } else { gw_tone }),
                ),
        )
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_col()
                .gap(px(2.0))
                .child(
                    text(p.gateway_display_name.clone())
                        .text_size(px(12.5))
                        .font_weight(if gw_selected {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(if gw_selected { theme.primary } else { theme.fg })
                        .truncate(),
                )
                .child(
                    text(gw_url)
                        .text_size(px(10.5))
                        .font_family(SharedString::from("monospace"))
                        .text_color(theme.fg_muted)
                        .truncate(),
                ),
        )
        .child(status_pill(
            p.gateway_state_label.clone(),
            gw_tone,
            true,
            theme,
        ));

    // ── Providers Section Header + Filter/Sort Popover ───────────────────
    let total_providers = p.providers.len();
    let filtered_providers = visible_providers.len();
    let prov_count_text = if filtered_providers != total_providers {
        format!("{filtered_providers}/{total_providers}")
    } else {
        total_providers.to_string()
    };
    let filter_active = filter != ProviderFilterKind::All || sort != ProviderSortKind::Name;

    let filter_trigger = button()
        .element_ref(&filter_anchor)
        .on_press(move || {
            local
                .filter_popover_open
                .set(!local.filter_popover_open.get_untracked());
        })
        .size(px(24.0))
        .rounded(px(6.0))
        .bg(if filter_active {
            with_alpha(theme.primary, if theme.dark { 0.22 } else { 0.14 })
        } else {
            rgba(0x00000000).into()
        })
        .flex_row()
        .items_center()
        .justify_center()
        .child(
            svg(icons::filter())
                .size(px(12.0))
                .text_color(if filter_active {
                    theme.primary
                } else {
                    theme.fg_muted
                }),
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

    let providers_head = view()
        .w_full()
        .px(px(4.0))
        .pt(px(10.0))
        .pb(px(4.0))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .child(
            button()
                .on_press(move || {
                    local
                        .providers_folded
                        .set(!local.providers_folded.get_untracked());
                })
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .px(px(4.0))
                .py(px(2.0))
                .rounded(px(6.0))
                .child(
                    svg(if providers_folded {
                        icons::chevron_right()
                    } else {
                        icons::chevron_down()
                    })
                    .size(px(12.0))
                    .text_color(theme.fg_muted),
                )
                .child(
                    text(locale.tr("Providers", "供应商", "供應商"))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg_secondary),
                )
                .child(muted_pill(prov_count_text, false, theme)),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .child(filter_trigger)
                .child(filter_popover),
        );

    let mut providers_list = view().w_full().flex_col().gap(px(4.0));
    if !providers_folded {
        if total_providers == 0 {
            let b_add = bridge.clone();
            providers_list = providers_list.child(sidebar_empty_add_card(
                locale.tr("New Provider", "新建供应商", "新增供應商"),
                theme,
                move || {
                    local.create_step_two.set(false);
                    b_add.send(ManagementCommand::OpenCreateProviderPage { preset_id: None });
                },
            ));
        } else if visible_providers.is_empty() {
            providers_list = providers_list.child(
                view().w_full().py(px(12.0)).px(px(8.0)).child(
                    text(locale.tr(
                        "No Provider matches.",
                        "没有匹配的供应商。",
                        "沒有符合的供應商。",
                    ))
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted),
                ),
            );
        } else {
            let sel_map = local.selected_provider_ids.get();
            for item in &visible_providers {
                let selected = matches!(
                    &p.selection,
                    ProviderWorkspaceSelection::Provider(id) if id == &item.id
                );
                let checked = selecting.then(|| sel_map.contains(&item.id));
                let pid = item.id.clone();
                let pid_check = item.id.clone();
                let b_sel = bridge.clone();

                providers_list = providers_list.child(render_provider_sidebar_row(
                    item,
                    selected,
                    checked,
                    &agents,
                    locale,
                    theme,
                    move || {
                        if local.selecting_mode.get_untracked() {
                            toggle_set_id(local.selected_provider_ids, &pid_check);
                        } else {
                            b_sel.send(ManagementCommand::SelectWorkspaceProvider {
                                profile_id: pid.clone(),
                            });
                        }
                    },
                    {
                        let pid_box = item.id.clone();
                        move || toggle_set_id(local.selected_provider_ids, &pid_box)
                    },
                ));
            }
        }
    }

    // ── Route Groups Section Header + Recommendations Trigger ────────────
    let total_routes = p.route_groups.len();
    let filtered_routes = visible_routes.len();
    let route_count_text = if filtered_routes != total_routes {
        format!("{filtered_routes}/{total_routes}")
    } else {
        total_routes.to_string()
    };

    let has_recs = !p.recommended_route_groups.is_empty();
    let drawer_open = local.recommendations_drawer_open.get();
    let rec_trigger = has_recs.then(|| {
        view()
            .tooltip(tonal_tooltip(
                locale.tr("Suggested route groups", "推荐的路由组", "推薦的路由組"),
                theme,
            ))
            .child(icon_btn(
                icons::sparkles(),
                24.0,
                12.0,
                if drawer_open {
                    theme.primary
                } else {
                    theme.fg_muted
                },
                false,
                theme,
                move || {
                    local
                        .recommendations_drawer_open
                        .set(!local.recommendations_drawer_open.get_untracked());
                },
            ))
    });

    let routes_head = view()
        .w_full()
        .px(px(4.0))
        .pt(px(12.0))
        .pb(px(4.0))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .child(
            button()
                .on_press(move || {
                    local
                        .routes_folded
                        .set(!local.routes_folded.get_untracked());
                })
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .px(px(4.0))
                .py(px(2.0))
                .rounded(px(6.0))
                .child(
                    svg(if routes_folded {
                        icons::chevron_right()
                    } else {
                        icons::chevron_down()
                    })
                    .size(px(12.0))
                    .text_color(theme.fg_muted),
                )
                .child(
                    text(locale.tr("Route groups", "路由组", "路由組"))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg_secondary),
                )
                .child(muted_pill(route_count_text, false, theme)),
        )
        .children(rec_trigger);

    let mut routes_list = view().w_full().flex_col().gap(px(4.0));
    if !routes_folded {
        if total_routes == 0 {
            let b_add = bridge.clone();
            routes_list = routes_list.child(sidebar_empty_add_card(
                locale.tr("New route group", "新建路由组", "新增路由組"),
                theme,
                move || b_add.send(ManagementCommand::OpenCreateRouteGroupPage),
            ));
        } else if visible_routes.is_empty() {
            routes_list = routes_list.child(
                view().w_full().py(px(12.0)).px(px(8.0)).child(
                    text(locale.tr(
                        "No route group matches.",
                        "没有匹配的路由组。",
                        "沒有符合的路由組。",
                    ))
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted),
                ),
            );
        } else {
            let sel_routes = local.selected_route_ids.get();
            for item in &visible_routes {
                let selected = matches!(
                    &p.selection,
                    ProviderWorkspaceSelection::RouteGroup(id) if id == &item.id
                );
                let checked = selecting.then(|| sel_routes.contains(&item.id));
                let rid = item.id.clone();
                let rid_check = item.id.clone();
                let b_sel = bridge.clone();

                routes_list = routes_list.child(render_route_sidebar_row(
                    item,
                    selected,
                    checked,
                    &agents,
                    locale,
                    theme,
                    move || {
                        if local.selecting_mode.get_untracked() {
                            toggle_set_id(local.selected_route_ids, &rid_check);
                        } else {
                            b_sel.send(ManagementCommand::SelectWorkspaceRouteGroup {
                                route_id: rid.clone(),
                            });
                        }
                    },
                    {
                        let rid_box = item.id.clone();
                        move || toggle_set_id(local.selected_route_ids, &rid_box)
                    },
                ));
            }
        }
    }

    // ── Scrollable Master List Body with Keyboard Navigation ─────────────
    let b_key = bridge.clone();
    let list_body = scroll().flex_1().min_h(px(0.0)).w_full().child(
        view()
            .w_full()
            .px(px(10.0))
            .pb(px(12.0))
            .flex_col()
            .gap(px(2.0))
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
                        dispatch_selection(&nav_targets[cur], &b_key);
                    }
                    _ => {}
                }
            })
            .child(gateway_card)
            .child(providers_head)
            .child(providers_list)
            .child(routes_head)
            .child(routes_list),
    );

    // ── Recommended Route Groups Bottom Sheet Drawer (docked inside sidebar) ─
    let rec_drawer = if drawer_open && has_recs {
        Some(render_recommendations_drawer(
            &p.recommended_route_groups,
            local,
            locale,
            theme,
            bridge.clone(),
        ))
    } else {
        None
    };

    // ── Footer: models.dev catalog freshness + Refresh ───────────────────
    let b_cat = bridge;
    let footer = view()
        .w_full()
        .flex_shrink_0()
        .px(px(12.0))
        .py(px(8.0))
        .bg(theme.sidebar_bg)
        .border_t_1()
        .border_color(theme.divider_border)
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            text(p.catalog_footer.summary_label.clone())
                .text_size(px(10.5))
                .text_color(theme.fg_muted)
                .truncate(),
        )
        .child(spinning_icon_btn(
            icons::refresh(),
            24.0,
            12.0,
            theme.fg_secondary,
            p.catalog_footer.refreshing,
            p.catalog_footer.refreshing,
            theme,
            move || b_cat.send(ManagementCommand::RefreshModelCatalog),
        ));

    view()
        .size_full()
        .flex_col()
        .min_h(px(0.0))
        .min_w(px(0.0))
        .bg(theme.sidebar_bg)
        .border_r_1()
        .border_color(theme.divider_border)
        .child(top_bar)
        .children(batch_bar)
        .child(list_body)
        .children(rec_drawer)
        .child(footer)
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

    view()
        .w_full()
        .flex_shrink_0()
        .px(px(10.0))
        .pb(px(8.0))
        .child(
            view()
                .w_full()
                .p(px(8.0))
                .rounded(px(9.0))
                .bg(theme.card_surface)
                .border_1()
                .border_color(theme.card_border)
                .flex_col()
                .gap(px(6.0))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            text(locale.tr_fmt(
                                "{n} selected",
                                "已选 {n} 项",
                                "已選 {n} 項",
                                &[("n", selected_count.to_string())],
                            ))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .tabular_nums()
                            .text_color(theme.fg),
                        )
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(4.0))
                                .child(ghost_btn(
                                    locale.tr("All", "全选", "全選"),
                                    None,
                                    all_selected,
                                    false,
                                    24.0,
                                    theme,
                                    move || {
                                        if all_selected {
                                            local.selected_provider_ids.set(BTreeSet::new());
                                            local.selected_route_ids.set(BTreeSet::new());
                                        } else {
                                            local.selected_provider_ids.set(
                                                visible_provider_ids.iter().cloned().collect(),
                                            );
                                            local
                                                .selected_route_ids
                                                .set(visible_route_ids.iter().cloned().collect());
                                        }
                                    },
                                ))
                                .child(ghost_btn(
                                    locale.tr("Done", "完成", "完成"),
                                    None,
                                    false,
                                    false,
                                    24.0,
                                    theme,
                                    move || {
                                        local.selecting_mode.set(false);
                                        local.selected_provider_ids.set(BTreeSet::new());
                                        local.selected_route_ids.set(BTreeSet::new());
                                    },
                                )),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .flex_wrap()
                        .gap(px(4.0))
                        .child(secondary_btn(
                            locale.tr("Enable", "启用", "啟用"),
                            None,
                            selected_count == 0,
                            true,
                            24.0,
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
                            24.0,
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
                            24.0,
                            theme,
                            move || {
                                confirm_modal.set(Some(
                                    ConfirmModalState::BatchDeleteWorkspaceRecords {
                                        provider_ids: p_del.clone(),
                                        route_ids: r_del.clone(),
                                    },
                                ));
                            },
                        )),
                ),
        )
        .into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_provider_sidebar_row(
    item: &crate::bridge::ProviderSidebarItem,
    selected: bool,
    checked: Option<bool>,
    agents: &[AgentTargetInfo],
    locale: NshLocale,
    theme: NshTheme,
    on_press: impl Fn() + 'static,
    on_toggle_check: impl Fn() + 'static,
) -> AnyElement {
    let base_bg = if selected {
        with_alpha(theme.primary, if theme.dark { 0.18 } else { 0.10 })
    } else {
        theme.card_surface
    };
    let hover_bg = if selected {
        with_alpha(theme.primary, if theme.dark { 0.24 } else { 0.15 })
    } else {
        theme.card_hover_bg
    };
    let base_border = if selected {
        with_alpha(theme.primary, if theme.dark { 0.46 } else { 0.36 })
    } else {
        theme.card_border
    };
    let hover_border = if selected {
        with_alpha(theme.primary, if theme.dark { 0.60 } else { 0.48 })
    } else {
        theme.card_hover_border
    };

    let status_dot_color = if !item.enabled {
        theme.fg_muted
    } else if item.needs_key {
        theme.warning
    } else {
        theme.success
    };

    let mut title_col = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_col()
        .gap(px(2.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(
                    text(item.display_name.clone())
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(12.5))
                        .font_weight(if selected {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(if selected { theme.primary } else { theme.fg })
                        .truncate(),
                ),
        );
    if item.needs_key {
        title_col = title_col.child(
            text(locale.tr("Needs a Key", "缺少密钥", "缺少金鑰"))
                .text_size(px(10.5))
                .text_color(theme.warning)
                .truncate(),
        );
    }

    let mut trailing = view()
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .flex_shrink_0();

    if !item.bound_agent_ids.is_empty() {
        trailing = trailing.child(compact_trailing_agent_logos(
            &item.bound_agent_ids,
            agents,
            theme,
        ));
    }

    if !item.enabled {
        trailing = trailing.child(muted_pill(locale.tr("Off", "停用", "停用"), false, theme));
    } else if item.favorite {
        trailing = trailing.child(
            svg(icons::star_filled())
                .size(px(12.0))
                .flex_shrink_0()
                .text_color(theme.warning),
        );
    }
    trailing = trailing.child(
        view()
            .size(px(6.5))
            .rounded_full()
            .flex_shrink_0()
            .bg(status_dot_color),
    );

    let row_btn = button()
        .on_press(on_press)
        .flex_1()
        .min_w(px(0.0))
        .px(px(10.0))
        .py(px(8.5))
        .rounded(px(9.0))
        .bg(base_bg)
        .border_1()
        .border_color(base_border)
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .transition_colors()
        .duration(110.0)
        .ease_out()
        .hover(move |s| s.bg(hover_bg).border_color(hover_border))
        .child(ws_bare_provider_mark(&item.brand_identity, 18.0, theme))
        .child(title_col)
        .child(trailing);

    if let Some(is_checked) = checked {
        view()
            .w_full()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .child(tonal_checkbox(is_checked, theme, on_toggle_check))
            .child(row_btn)
            .into_element()
    } else {
        row_btn.w_full().into_element()
    }
}

#[allow(clippy::too_many_arguments)]
fn render_route_sidebar_row(
    item: &crate::bridge::RouteGroupSidebarItem,
    selected: bool,
    checked: Option<bool>,
    agents: &[AgentTargetInfo],
    locale: NshLocale,
    theme: NshTheme,
    on_press: impl Fn() + 'static,
    on_toggle_check: impl Fn() + 'static,
) -> AnyElement {
    let base_bg = if selected {
        with_alpha(theme.primary, if theme.dark { 0.18 } else { 0.10 })
    } else {
        theme.card_surface
    };
    let hover_bg = if selected {
        with_alpha(theme.primary, if theme.dark { 0.24 } else { 0.15 })
    } else {
        theme.card_hover_bg
    };
    let base_border = if selected {
        with_alpha(theme.primary, if theme.dark { 0.46 } else { 0.36 })
    } else {
        theme.card_border
    };
    let hover_border = if selected {
        with_alpha(theme.primary, if theme.dark { 0.60 } else { 0.48 })
    } else {
        theme.card_hover_border
    };

    let mut trailing = view()
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .flex_shrink_0();

    if !item.bound_agent_ids.is_empty() {
        trailing = trailing.child(compact_trailing_agent_logos(
            &item.bound_agent_ids,
            agents,
            theme,
        ));
    }

    if !item.enabled {
        trailing = trailing.child(muted_pill(locale.tr("Off", "停用", "停用"), false, theme));
    }
    trailing = trailing.child(view().size(px(6.5)).rounded_full().flex_shrink_0().bg(
        if item.enabled {
            theme.success
        } else {
            theme.fg_muted
        },
    ));

    let row_btn = button()
        .on_press(on_press)
        .flex_1()
        .min_w(px(0.0))
        .px(px(10.0))
        .py(px(8.5))
        .rounded(px(9.0))
        .bg(base_bg)
        .border_1()
        .border_color(base_border)
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .transition_colors()
        .duration(110.0)
        .ease_out()
        .hover(move |s| s.bg(hover_bg).border_color(hover_border))
        .child(
            svg(icons::route())
                .size(px(16.0))
                .flex_shrink_0()
                .text_color(if selected {
                    theme.primary
                } else {
                    theme.fg_secondary
                }),
        )
        .child(
            text(item.display_name.clone())
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(12.5))
                .font_weight(if selected {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(if selected { theme.primary } else { theme.fg })
                .truncate(),
        )
        .child(trailing);

    if let Some(is_checked) = checked {
        view()
            .w_full()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .child(tonal_checkbox(is_checked, theme, on_toggle_check))
            .child(row_btn)
            .into_element()
    } else {
        row_btn.w_full().into_element()
    }
}

/// Trailing compact Agent logo cluster capped at `MAX_SIDEBAR_AGENT_LOGOS` (5)
/// plus a `+N` overflow badge with tooltip listing all bound Agents.
fn compact_trailing_agent_logos(
    agent_ids: &[String],
    agents: &[AgentTargetInfo],
    theme: NshTheme,
) -> AnyElement {
    let map: BTreeMap<&str, &AgentTargetInfo> = agents.iter().map(|a| (a.id.as_str(), a)).collect();

    let all_names: String = agent_ids
        .iter()
        .map(|id| {
            map.get(id.as_str())
                .map(|a| a.display_name.as_str())
                .unwrap_or(id.as_str())
        })
        .collect::<Vec<_>>()
        .join(", ");

    let mut row = view()
        .flex_row()
        .items_center()
        .gap(px(3.0))
        .flex_shrink_0()
        .tooltip(tonal_tooltip(all_names, theme));

    for id in agent_ids.iter().take(MAX_SIDEBAR_AGENT_LOGOS) {
        let identity = map
            .get(id.as_str())
            .map(|a| a.brand_identity.as_str())
            .unwrap_or(id.as_str());
        row = row.child(icons::agent_brand_logo(
            identity,
            false,
            12.0,
            theme.fg_secondary,
            theme.fg_muted,
        ));
    }

    if agent_ids.len() > MAX_SIDEBAR_AGENT_LOGOS {
        let rest = agent_ids.len() - MAX_SIDEBAR_AGENT_LOGOS;
        row = row.child(
            view()
                .px(px(4.0))
                .py(px(1.0))
                .rounded(px(4.0))
                .bg(theme.segmented_track(true))
                .child(
                    text(format!("+{rest}"))
                        .text_size(px(9.5))
                        .font_weight(FontWeight::MEDIUM)
                        .tabular_nums()
                        .text_color(theme.fg_muted),
                ),
        );
    }

    row.into_element()
}

fn tonal_checkbox(checked: bool, theme: NshTheme, on_press: impl Fn() + 'static) -> AnyElement {
    let bg = if checked {
        theme.primary
    } else {
        theme.segmented_track(false)
    };
    let mut box_btn = button()
        .on_press(on_press)
        .size(px(16.0))
        .rounded(px(4.0))
        .bg(bg)
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .justify_center();
    if checked {
        box_btn = box_btn.child(
            svg(icons::check())
                .size(px(11.0))
                .text_color(vibex_nsh_ui::contrast_fg(theme.primary)),
        );
    }
    box_btn.into_element()
}

fn sidebar_empty_add_card(
    label: &'static str,
    theme: NshTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let hover = theme.card_hover_bg;
    let hover_border = theme.card_hover_border;
    button()
        .on_press(on_press)
        .w_full()
        .h(px(40.0))
        .px(px(12.0))
        .rounded(px(10.0))
        .bg(theme.card_surface)
        .border_1()
        .border_color(theme.card_border)
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .transition_colors()
        .duration(110.0)
        .ease_out()
        .hover(move |s| s.bg(hover).border_color(hover_border))
        .child(svg(icons::plus()).size(px(14.0)).text_color(theme.fg_muted))
        .child(
            text(label)
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_secondary),
        )
        .into_element()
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
        row = row.child(svg(icons::check()).size(px(12.0)).text_color(theme.primary));
    }
    row.into_element()
}

/// Docked bottom sheet drawer for Recommended Route Groups inside the sidebar:
/// rounded top `16px`, grabber `40×4px`, min `148px`, default `260px`, close
/// threshold `172px`, keyboard resize step `24px`, one-click create & permanent
/// dismiss.
fn render_recommendations_drawer(
    recs: &[RecommendedRouteGroupView],
    local: ProvidersLocalState,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let h = local
        .recommendations_drawer_height
        .get()
        .clamp(DRAWER_MIN_HEIGHT, DRAWER_MAX_HEIGHT);
    let grabber_color = mix_hsla(
        theme.surface_elevated,
        theme.fg_muted,
        if theme.dark { 0.45 } else { 0.35 },
    );

    let b_dismiss = bridge.clone();

    let grabber = view()
        .w_full()
        .pt(px(8.0))
        .pb(px(4.0))
        .flex_row()
        .items_center()
        .justify_center()
        .on_key_down(move |ev: &KeyEvent| {
            let cur = local.recommendations_drawer_height.get_untracked();
            match ev.key.as_str() {
                "ArrowUp" => {
                    local
                        .recommendations_drawer_height
                        .set((cur + DRAWER_KEY_STEP).min(DRAWER_MAX_HEIGHT));
                }
                "ArrowDown" => {
                    let next = cur - DRAWER_KEY_STEP;
                    if next < DRAWER_CLOSE_THRESHOLD {
                        local.recommendations_drawer_open.set(false);
                        local
                            .recommendations_drawer_height
                            .set(DRAWER_DEFAULT_HEIGHT);
                    } else {
                        local
                            .recommendations_drawer_height
                            .set(next.max(DRAWER_MIN_HEIGHT));
                    }
                }
                "Home" => local.recommendations_drawer_height.set(DRAWER_MAX_HEIGHT),
                "End" => local.recommendations_drawer_height.set(DRAWER_MIN_HEIGHT),
                "Escape" => local.recommendations_drawer_open.set(false),
                _ => {}
            }
        })
        .child(
            view()
                .w(px(40.0))
                .h(px(4.0))
                .rounded_full()
                .bg(grabber_color),
        );

    let header = view()
        .w_full()
        .px(px(12.0))
        .pb(px(6.0))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(
                    svg(icons::sparkles())
                        .size(px(13.0))
                        .text_color(theme.primary),
                )
                .child(
                    text(locale.tr("Suggested route groups", "推荐的路由组", "推薦的路由組"))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg),
                ),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(2.0))
                .child(ghost_btn(
                    locale.tr("Dismiss", "不再提示", "不再提示"),
                    None,
                    false,
                    false,
                    24.0,
                    theme,
                    move || {
                        local.recommendations_drawer_open.set(false);
                        b_dismiss.send(ManagementCommand::DismissRecommendedRouteGroups);
                    },
                ))
                .child(icon_btn(
                    icons::x_mark(),
                    24.0,
                    12.0,
                    theme.fg_muted,
                    false,
                    theme,
                    move || local.recommendations_drawer_open.set(false),
                )),
        );

    let mut cards = view()
        .w_full()
        .px(px(10.0))
        .pb(px(10.0))
        .flex_col()
        .gap(px(8.0));
    for rec in recs {
        let key = rec.key.clone();
        let b_create = bridge.clone();
        cards = cards.child(
            view()
                .w_full()
                .p(px(10.0))
                .rounded(px(10.0))
                .bg(theme.nested_tile_bg())
                .flex_col()
                .gap(px(6.0))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            text(rec.display_name.clone())
                                .text_size(px(12.0))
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
                        .text_size(px(11.0))
                        .text_color(theme.fg_muted),
                )
                .child(
                    text(rec.member_summaries.join(" → "))
                        .text_size(px(10.5))
                        .font_family(SharedString::from("monospace"))
                        .text_color(theme.fg_secondary)
                        .truncate(),
                )
                .child(view().w_full().flex_row().justify_end().child(primary_btn(
                    locale.tr("Create", "一键创建", "一鍵建立"),
                    None,
                    false,
                    26.0,
                    theme,
                    move || {
                        b_create.send(ManagementCommand::CreateRecommendedRouteGroup {
                            key: key.clone(),
                        });
                    },
                ))),
        );
    }

    view()
        .w_full()
        .h(px(h))
        .flex_shrink_0()
        .rounded_t(px(16.0))
        .bg(theme.surface_elevated)
        .shadow_lg()
        .flex_col()
        .overflow_hidden()
        .child(grabber)
        .child(header)
        .child(scroll().flex_1().min_h(px(0.0)).w_full().child(cards))
        .into_element()
}
