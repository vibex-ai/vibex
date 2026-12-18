//! Official MCP Market catalog grid, transport filters, pager, and transparent
//! install review form (command preview, env/header inputs, agent enablement).

use std::sync::Arc;

use nsh_base::button;
use nsh_core::prelude::*;
use vibex_core::{MarketEnvTarget, McpMarketEntry, McpMarketTransportFilter};
use vibex_nsh_ui::{
    FilterChipItem, NshLocale, NshTheme, breadcrumb_header, callout_banner, empty_state,
    filter_chip_bar, ghost_btn, icons, mix_hsla, muted_pill, pagination_bar, primary_btn,
    secondary_btn, secret_field, section_card, skeleton_bar, status_badge, text_field,
    text_field_interactive, tonal_tooltip,
};

use crate::{
    bridge::{
        MARKET_PAGE_SIZE, ManagementBridge, ManagementCommand, ManagementSnapshot,
        market_timestamp_date, mcp_market_command_preview,
    },
    i18n,
    mcp::McpLocalState,
    shared::{MatrixAgentRow, agent_enablement_matrix_card, resource_mark_slot},
};

/// Top-level MCP Market router (catalog grid vs install review).
pub fn render_mcp_market(
    snap: ManagementSnapshot,
    local: McpLocalState,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    if let Some(target) = snap.mcp.market_install_target.clone() {
        return render_mcp_install_review(&snap, target, local, theme, bridge);
    }
    render_mcp_market_catalog(&snap, local, theme, bridge)
}

fn render_mcp_market_catalog(
    snap: &ManagementSnapshot,
    local: McpLocalState,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let mcp = &snap.mcp;

    let b_change = bridge.clone();
    let b_submit = bridge.clone();
    let search_input = text_field_interactive(
        move || local.market_query.get(),
        locale.tr("Search MCP registry", "搜索 MCP 注册表", "搜尋 MCP 註冊表"),
        false,
        false,
        false,
        None,
        false,
        false,
        theme,
        move |val| {
            local.market_query.set(val.clone());
            b_change.send(ManagementCommand::McpMarketQueryChanged {
                query: val,
                immediate: false,
            });
        },
        move |val| {
            local.market_query.set(val.clone());
            b_submit.send(ManagementCommand::McpMarketQueryChanged {
                query: val,
                immediate: true,
            });
        },
    );

    let active_transport = match mcp.market_transport {
        None => "all",
        Some(McpMarketTransportFilter::Local) => "local",
        Some(McpMarketTransportFilter::Remote) => "remote",
    };
    let b_filter = bridge.clone();
    let transport_chips = filter_chip_bar(
        vec![
            FilterChipItem::new("all", locale.tr("All", "全部", "全部")),
            FilterChipItem::new(
                "local",
                locale.tr("Local (stdio)", "本地 (stdio)", "本地 (stdio)"),
            ),
            FilterChipItem::new(
                "remote",
                locale.tr("Remote (HTTP/SSE)", "远程 (HTTP/SSE)", "遠端 (HTTP/SSE)"),
            ),
        ],
        active_transport,
        theme,
        move |id| {
            let filter = match id.as_str() {
                "local" => Some(McpMarketTransportFilter::Local),
                "remote" => Some(McpMarketTransportFilter::Remote),
                _ => None,
            };
            b_filter.send(ManagementCommand::SetMcpMarketTransport { transport: filter });
        },
    );

    let header = view()
        .w_full()
        .flex_shrink_0()
        .px(px(24.0))
        .pt(px(18.0))
        .pb(px(12.0))
        .flex_col()
        .gap(px(10.0))
        .child(
            view()
                .flex_col()
                .gap(px(3.0))
                .child(
                    text(locale.tr("MCP market", "MCP 市场", "MCP 市集"))
                        .text_size(px(17.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg),
                )
                .child(
                    text(locale.tr(
                        "Browse the official registry. The exact command is shown before anything is saved.",
                        "浏览官方 MCP 注册表。保存前会完整展示将执行的命令或端点。",
                        "瀏覽官方 MCP 註冊表。儲存前會完整顯示將執行的指令或端點。",
                    ))
                    .text_size(px(12.0))
                    .text_color(theme.fg_muted),
                ),
        )
        .child(
            view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(10.0))
                .child(view().flex_1().min_w(px(220.0)).child(search_input))
                .child(transport_chips),
        );

    let mut body_col = view()
        .w_full()
        .px(px(24.0))
        .pb(px(18.0))
        .flex_col()
        .gap(px(12.0));

    if let Some(err) = &mcp.market_error {
        body_col = body_col.child(callout_banner(
            icons::alert_triangle(),
            err.clone(),
            theme.danger,
            None,
            theme,
        ));
    }

    if mcp.market_loading && mcp.market_entries.is_empty() {
        let mut skel = view().w_full().flex_col().gap(px(10.0));
        for _ in 0..4 {
            skel = skel.child(
                view()
                    .w_full()
                    .p(px(14.0))
                    .rounded(px(12.0))
                    .bg(theme.surface_card)
                    .flex_row()
                    .items_center()
                    .gap(px(12.0))
                    .child(skeleton_bar(Some(38.0), 38.0, theme))
                    .child(
                        view()
                            .flex_1()
                            .flex_col()
                            .gap(px(6.0))
                            .child(skeleton_bar(Some(180.0), 13.0, theme))
                            .child(skeleton_bar(None, 11.0, theme)),
                    ),
            );
        }
        body_col = body_col.child(skel);
    } else if mcp.market_entries.is_empty() {
        let clear_cta = mcp.market_transport.map(|_| {
            let b_clear = bridge.clone();
            secondary_btn(
                locale.tr("Clear filter", "清除筛选", "清除篩選"),
                None,
                false,
                false,
                30.0,
                theme,
                move || b_clear.send(ManagementCommand::SetMcpMarketTransport { transport: None }),
            )
        });
        body_col = body_col.child(empty_state(
            icons::package(),
            locale.tr(
                "No MCP servers found",
                "未找到匹配的 MCP 服务器",
                "未找到符合的 MCP 伺服器",
            ),
            Some(
                locale
                    .tr(
                        "Try a different keyword or adjust the transport filter.",
                        "请尝试更换搜索关键词或调整传输方式筛选。",
                        "請嘗試更換搜尋關鍵字或調整傳輸方式篩選。",
                    )
                    .to_string(),
            ),
            clear_cta,
            theme,
        ));
    } else {
        let mut grid = view().w_full().flex_row().flex_wrap().gap(px(10.0));
        for entry in &mcp.market_entries {
            let installed = mcp.servers.iter().any(|s| s.display_name == entry.name);
            let icon_uri = snap
                .market_icons
                .get(&entry.id)
                .or_else(|| {
                    entry
                        .icon_url
                        .as_deref()
                        .and_then(|u| snap.market_icons.get(u))
                })
                .map(String::as_str);
            grid = grid.child(render_mcp_market_card(
                entry,
                installed,
                icon_uri,
                locale,
                theme,
                bridge.clone(),
            ));
        }
        body_col = body_col.child(grid);
    }

    let effective_total = if mcp.market_has_more {
        mcp.market_total.max(mcp.market_page * MARKET_PAGE_SIZE) + MARKET_PAGE_SIZE
    } else {
        mcp.market_total.max(mcp.market_entries.len())
    };
    let total_pages = effective_total.div_ceil(MARKET_PAGE_SIZE).max(1);
    let b_page = bridge;

    let mut footer = view()
        .w_full()
        .flex_shrink_0()
        .px(px(24.0))
        .py(px(10.0))
        .bg(theme.surface_card)
        .flex_col()
        .gap(px(4.0))
        .child(pagination_bar(
            mcp.market_page,
            total_pages,
            Some(mcp.market_total.max(mcp.market_entries.len())),
            locale,
            theme,
            move |page| b_page.send(ManagementCommand::SetMcpMarketPage { page }),
        ));

    if mcp.market_has_more {
        footer = footer.child(
            text(locale.tr(
                "More results on the registry",
                "注册表还有更多结果",
                "註冊表還有更多結果",
            ))
            .text_size(px(11.0))
            .text_color(theme.fg_muted),
        );
    }

    view()
        .size_full()
        .flex_col()
        .min_h(px(0.0))
        .min_w(px(0.0))
        .child(header)
        .child(scroll().flex_1().min_h(px(0.0)).w_full().child(body_col))
        .child(footer)
        .into_element()
}

fn render_mcp_market_card(
    entry: &McpMarketEntry,
    installed: bool,
    icon_uri: Option<&str>,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let hover_bg = mix_hsla(
        theme.surface_card,
        theme.fg,
        if theme.dark { 0.06 } else { 0.035 },
    );

    let mut meta_parts = Vec::new();
    if let Some(author) = entry.author.as_deref().filter(|s| !s.trim().is_empty()) {
        meta_parts.push(author.trim().to_string());
    }
    if let Some(version) = entry.version.as_deref().filter(|s| !s.trim().is_empty()) {
        meta_parts.push(format!("v{}", version.trim().trim_start_matches('v')));
    }
    if let Some(date) = entry.updated_at.as_deref().and_then(market_timestamp_date) {
        meta_parts.push(locale.tr_fmt(
            "Updated {date}",
            "更新于 {date}",
            "更新於 {date}",
            &[("date", date.to_string())],
        ));
    }
    if let Some(kind) = entry
        .package_kind
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        meta_parts.push(kind.to_string());
    }
    let meta_line = meta_parts.join(" · ");

    let command_preview = mcp_market_command_preview(entry);
    let required_env_count = entry.env.iter().filter(|e| e.required).count();
    let total_env_count = entry.env.len();

    let id_card = entry.id.clone();
    let b_card = bridge.clone();

    let mut title_row = view()
        .flex_row()
        .items_center()
        .flex_wrap()
        .gap(px(6.0))
        .child(
            text(entry.name.clone())
                .text_size(px(13.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg)
                .truncate(),
        )
        .child(muted_pill(
            i18n::mcp_transport_label(entry.transport),
            true,
            theme,
        ));

    if let Some((badge, tone)) = mcp_lifecycle_badge(entry.status.as_deref(), locale, theme) {
        title_row = title_row.child(status_badge(badge, tone));
    }

    if installed {
        title_row = title_row.child(status_badge(
            locale.tr("Installed", "已安装", "已安裝"),
            theme.success,
        ));
    }
    if required_env_count > 0 {
        title_row = title_row.child(status_badge(
            locale.tr_fmt(
                "{n} env required",
                "需配置 {n} 项参数",
                "需設定 {n} 項參數",
                &[("n", required_env_count.to_string())],
            ),
            theme.warning,
        ));
    } else if total_env_count > 0 {
        title_row = title_row.child(muted_pill(
            locale.tr_fmt(
                "{n} optional env",
                "{n} 项可选参数",
                "{n} 項可選參數",
                &[("n", total_env_count.to_string())],
            ),
            false,
            theme,
        ));
    }

    let mut head_text = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_col()
        .gap(px(2.0))
        .child(title_row);

    if !meta_line.is_empty() {
        head_text = head_text.child(
            text(meta_line)
                .text_size(px(11.0))
                .text_color(theme.fg_muted)
                .truncate(),
        );
    }

    let mut card_body = view().w_full().flex_col().gap(px(8.0)).child(
        view()
            .w_full()
            .flex_row()
            .items_start()
            .gap(px(10.0))
            .child(resource_mark_slot(icon_uri, icons::plug(), 36.0, theme))
            .child(head_text),
    );

    if let Some(desc) = entry
        .description
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        card_body = card_body.child(
            view().w_full().max_h(px(35.0)).overflow_hidden().child(
                text(desc.to_string())
                    .text_size(px(12.0))
                    .line_height(px(17.5))
                    .text_color(theme.fg_secondary),
            ),
        );
    }

    if !command_preview.is_empty() {
        card_body = card_body.child(
            view()
                .w_full()
                .px(px(9.0))
                .py(px(6.0))
                .rounded(px(7.0))
                .bg(theme.nested_tile_bg())
                .child(
                    text(command_preview)
                        .text_size(px(11.0))
                        .font_family(SharedString::from("monospace"))
                        .text_color(theme.fg_secondary)
                        .truncate(),
                ),
        );
    }

    // Sibling footer actions so external links don't collide with card click
    let mut actions = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .pt(px(2.0));

    let mut links = view().flex_row().items_center().gap(px(4.0));
    if let Some(url) = entry
        .homepage
        .as_deref()
        .or(entry.repository.as_deref())
        .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
    {
        let u = url.to_string();
        let b_link = bridge.clone();
        links = links.child(
            view()
                .tooltip(tonal_tooltip(u.clone(), theme))
                .child(ghost_btn(
                    locale.tr("Homepage", "主页", "主頁"),
                    None,
                    false,
                    false,
                    28.0,
                    theme,
                    move || b_link.send(ManagementCommand::OpenExternalUrl { url: u.clone() }),
                )),
        );
    }

    let id_btn = entry.id.clone();
    let b_btn = bridge;
    let install_label = if installed {
        locale.tr("Reinstall", "重新安装", "重新安裝")
    } else {
        locale.tr("Install", "安装", "安裝")
    };

    actions = actions.child(links).child(secondary_btn(
        install_label,
        None,
        false,
        false,
        28.0,
        theme,
        move || {
            b_btn.send(ManagementCommand::BeginMcpMarketInstall {
                entry_id: id_btn.clone(),
            })
        },
    ));

    view()
        .flex_1()
        .min_w(px(280.0))
        .rounded(px(12.0))
        .bg(theme.surface_card)
        .p(px(14.0))
        .flex_col()
        .justify_between()
        .gap(px(10.0))
        .child(
            button()
                .on_press(move || {
                    b_card.send(ManagementCommand::BeginMcpMarketInstall {
                        entry_id: id_card.clone(),
                    })
                })
                .w_full()
                .rounded(px(8.0))
                .bg(rgba(0x00000000))
                .transition_colors()
                .duration(110.0)
                .ease_out()
                .hover(move |s| s.bg(hover_bg))
                .child(card_body),
        )
        .child(actions)
        .into_element()
}

fn render_mcp_install_review(
    snap: &ManagementSnapshot,
    target: McpMarketEntry,
    local: McpLocalState,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let installed = snap
        .mcp
        .servers
        .iter()
        .any(|s| s.display_name == target.name);
    let busy = snap.mcp.busy_action.is_some();
    let icon_uri = snap
        .market_icons
        .get(&target.id)
        .or_else(|| {
            target
                .icon_url
                .as_deref()
                .and_then(|u| snap.market_icons.get(u))
        })
        .map(String::as_str);

    let b_back = bridge.clone();
    let header_actions = target
        .homepage
        .as_deref()
        .or(target.repository.as_deref())
        .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
        .map(|u| {
            let url = u.to_string();
            let b_link = bridge.clone();
            ghost_btn(
                locale.tr("Homepage", "主页", "主頁"),
                None,
                false,
                false,
                28.0,
                theme,
                move || b_link.send(ManagementCommand::OpenExternalUrl { url: url.clone() }),
            )
        });

    let header = view()
        .w_full()
        .flex_shrink_0()
        .px(px(24.0))
        .pt(px(18.0))
        .pb(px(12.0))
        .child(breadcrumb_header(
            vec![
                locale.tr("MCP market", "MCP 市场", "MCP 市集").to_string(),
                target.name.clone(),
            ],
            header_actions,
            theme,
            move |idx| {
                if idx == 0 {
                    b_back.send(ManagementCommand::CancelMcpMarketInstall);
                }
            },
        ));

    let error_slot = dynamic(move || {
        if let Some(err) = local.install_error.get() {
            callout_banner(icons::alert_triangle(), err, theme.danger, None, theme)
        } else {
            view().size(px(0.0)).into_element()
        }
    });

    // Identity + command preview card
    let cmd_preview = mcp_market_command_preview(&target);
    let mut review_title_row = view()
        .flex_row()
        .items_center()
        .flex_wrap()
        .gap(px(6.0))
        .child(
            text(target.name.clone())
                .text_size(px(15.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg),
        )
        .child(muted_pill(
            i18n::mcp_transport_label(target.transport),
            true,
            theme,
        ));
    if let Some((badge, tone)) = mcp_lifecycle_badge(target.status.as_deref(), locale, theme) {
        review_title_row = review_title_row.child(status_badge(badge, tone));
    }

    let mut review_meta = Vec::new();
    if let Some(author) = target.author.as_deref().filter(|s| !s.trim().is_empty()) {
        review_meta.push(author.trim().to_string());
    }
    if let Some(version) = target.version.as_deref().filter(|s| !s.trim().is_empty()) {
        review_meta.push(format!("v{}", version.trim().trim_start_matches('v')));
    }
    if let Some(date) = target.updated_at.as_deref().and_then(market_timestamp_date) {
        review_meta.push(locale.tr_fmt(
            "Updated {date}",
            "更新于 {date}",
            "更新於 {date}",
            &[("date", date.to_string())],
        ));
    }

    let mut intro_children: Vec<AnyElement> = vec![
        view()
            .w_full()
            .flex_row()
            .items_center()
            .gap(px(12.0))
            .child(resource_mark_slot(icon_uri, icons::plug(), 40.0, theme))
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex_col()
                    .gap(px(3.0))
                    .child(review_title_row)
                    .children((!review_meta.is_empty()).then(|| {
                        text(review_meta.join(" · "))
                            .text_size(px(11.0))
                            .text_color(theme.fg_muted)
                    }))
                    .child(
                        text(target.description.clone().unwrap_or_default())
                            .text_size(px(12.0))
                            .text_color(theme.fg_secondary),
                    ),
            )
            .into_element(),
    ];

    if !cmd_preview.is_empty() {
        intro_children.push(
            view()
                .w_full()
                .flex_col()
                .gap(px(5.0))
                .child(
                    text(locale.tr(
                        "Command to be saved",
                        "即将保存的启动命令 / 端点",
                        "即將儲存的啟動指令 / 端點",
                    ))
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg_muted),
                )
                .child(
                    view()
                        .w_full()
                        .p(px(10.0))
                        .rounded(px(8.0))
                        .bg(theme.nested_tile_bg())
                        .child(
                            text(cmd_preview)
                                .text_size(px(12.0))
                                .font_family(SharedString::from("monospace"))
                                .text_color(theme.fg),
                        ),
                )
                .into_element(),
        );
    }

    let mut body = view()
        .w_full()
        .px(px(24.0))
        .pb(px(24.0))
        .flex_col()
        .gap(px(14.0))
        .child(error_slot)
        .child(section_card(
            Some(locale.tr("Review before install", "安装前审查", "安裝前審查")),
            None,
            None,
            intro_children,
            theme,
        ));

    if !target.env.is_empty() {
        let mut env_children = Vec::new();
        for req in &target.env {
            let key = req.name.clone();
            let key_read = key.clone();
            let key_write = key.clone();
            let placeholder = req
                .placeholder
                .clone()
                .or_else(|| req.description.clone())
                .unwrap_or_else(|| req.name.clone());

            let mut label_row = view()
                .flex_row()
                .items_center()
                .flex_wrap()
                .gap(px(6.0))
                .child(
                    text(req.name.clone())
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .font_family(SharedString::from("monospace"))
                        .text_color(theme.fg),
                );
            if req.required {
                label_row = label_row.child(status_badge(
                    locale.tr("Required", "必填", "必填"),
                    theme.warning,
                ));
            }
            if req.target == Some(MarketEnvTarget::Header) {
                label_row = label_row.child(muted_pill(
                    locale.tr("Header", "请求头", "請求標頭"),
                    false,
                    theme,
                ));
            }

            let control = if req.secret {
                let revealed = signal(false);
                secret_field(
                    move || {
                        local
                            .install_env
                            .get()
                            .get(&key_read)
                            .cloned()
                            .unwrap_or_default()
                    },
                    placeholder,
                    revealed,
                    false,
                    None,
                    theme,
                    move |val| {
                        let mut map = local.install_env.get_untracked();
                        map.insert(key_write.clone(), val);
                        local.install_env.set(map);
                        local.install_error.set(None);
                    },
                    None,
                )
            } else {
                text_field(
                    move || {
                        local
                            .install_env
                            .get()
                            .get(&key_read)
                            .cloned()
                            .unwrap_or_default()
                    },
                    placeholder,
                    true,
                    false,
                    false,
                    None,
                    theme,
                    move |val| {
                        let mut map = local.install_env.get_untracked();
                        map.insert(key_write.clone(), val);
                        local.install_env.set(map);
                        local.install_error.set(None);
                    },
                )
            };

            let mut row = view()
                .w_full()
                .flex_col()
                .gap(px(4.0))
                .child(label_row)
                .child(control);
            if let Some(desc) = req.description.as_deref().filter(|s| !s.trim().is_empty()) {
                row = row.child(
                    text(desc.to_string())
                        .text_size(px(11.0))
                        .text_color(theme.fg_muted),
                );
            }
            env_children.push(row.into_element());
        }

        body = body.child(section_card(
            Some(locale.tr("Environment variables", "环境变量与凭据", "環境變數與憑證")),
            None,
            None,
            env_children,
            theme,
        ));
    }

    // Reactive agent enablement matrix for install target
    let agents = snap.agents.clone();
    let matrix_slot = dynamic(move || {
        let selected_set = local.install_agents.get();
        let rows: Vec<MatrixAgentRow> = agents
            .iter()
            .filter(|a| a.added)
            .map(|a| MatrixAgentRow {
                agent_id: a.id.clone(),
                display_name: a.display_name.clone(),
                brand_identity: a.brand_identity.clone(),
                enabled: selected_set.contains(&a.id),
                source_kind: None,
            })
            .collect();
        let all_ids: Vec<String> = agents
            .iter()
            .filter(|a| a.added)
            .map(|a| a.id.clone())
            .collect();

        agent_enablement_matrix_card(
            rows,
            busy,
            locale,
            theme,
            move |agent_id, enabled| {
                let mut set = local.install_agents.get_untracked();
                if enabled {
                    set.insert(agent_id);
                } else {
                    set.remove(&agent_id);
                }
                local.install_agents.set(set);
            },
            move |enable_all| {
                if enable_all {
                    local.install_agents.set(all_ids.iter().cloned().collect());
                } else {
                    local.install_agents.set(Default::default());
                }
            },
        )
    });
    body = body.child(matrix_slot);

    let b_cancel = bridge.clone();
    let b_confirm = bridge;
    let required_keys: Vec<String> = target
        .env
        .iter()
        .filter(|e| e.required)
        .map(|e| e.name.clone())
        .collect();

    let footer = view()
        .w_full()
        .flex_shrink_0()
        .px(px(24.0))
        .py(px(12.0))
        .bg(theme.surface_card)
        .flex_row()
        .items_center()
        .justify_end()
        .gap(px(8.0))
        .child(secondary_btn(
            locale.tr("Cancel", "取消", "取消"),
            None,
            busy,
            false,
            32.0,
            theme,
            move || b_cancel.send(ManagementCommand::CancelMcpMarketInstall),
        ))
        .child(primary_btn(
            if installed {
                locale.tr("Reinstall", "重新安装", "重新安裝")
            } else {
                locale.tr("Install", "安装", "安裝")
            },
            None,
            busy,
            32.0,
            theme,
            move || {
                let env_map = local.install_env.get_untracked();
                let missing: Vec<&str> = required_keys
                    .iter()
                    .filter(|k| env_map.get(*k).is_none_or(|v| v.trim().is_empty()))
                    .map(String::as_str)
                    .collect();
                if !missing.is_empty() {
                    local.install_error.set(Some(locale.tr_fmt(
                        "Fill in required values: {names}",
                        "请先填写必填项：{names}",
                        "請先填寫必填項：{names}",
                        &[("names", missing.join(", "))],
                    )));
                    return;
                }
                local.install_error.set(None);
                let enable_agent_ids: Vec<String> =
                    local.install_agents.get_untracked().into_iter().collect();
                b_confirm.send(ManagementCommand::ConfirmMcpMarketInstall {
                    env_values: env_map,
                    enable_agent_ids,
                });
            },
        ));

    view()
        .size_full()
        .flex_col()
        .min_h(px(0.0))
        .min_w(px(0.0))
        .child(header)
        .child(scroll().flex_1().min_h(px(0.0)).w_full().child(body))
        .child(footer)
        .into_element()
}

fn mcp_lifecycle_badge(
    status: Option<&str>,
    locale: NshLocale,
    theme: NshTheme,
) -> Option<(&'static str, Hsla)> {
    match status.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("deprecated") => Some((locale.tr("Deprecated", "已弃用", "已棄用"), theme.warning)),
        Some("deleted") => Some((locale.tr("Removed", "已下架", "已下架"), theme.danger)),
        _ => None,
    }
}
