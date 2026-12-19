//! Official MCP catalog grid (1–3 equal-width engineering cards, in-flow
//! pagination) and centered install review workbench (command/endpoint preview,
//! external homepage/repository links, env/header inputs, agent enablement).

use std::sync::Arc;

use nsh_base::button;
use nsh_core::prelude::*;
use vibex_core::{MarketEnvTarget, McpMarketEntry};
use vibex_nsh_ui::{
    NshLocale, NshTheme, breadcrumb_header, callout_banner, card_grid, centered_stage,
    clamp_card_summary, empty_state, ghost_btn, icons, muted_pill, outline_action_btn,
    pagination_bar, primary_btn, secondary_btn, secret_field, section_card, skeleton_bar,
    status_badge, text_field, tonal_tile, tonal_tooltip, workbench_card,
};

use crate::{
    bridge::{
        MARKET_PAGE_SIZE, ManagementBridge, ManagementCommand, ManagementSnapshot,
        market_timestamp_date, mcp_market_command_preview,
    },
    i18n,
    mcp::McpLocalState,
    shared::{
        DETAIL_STAGE_MAX_WIDTH, MatrixAgentRow, STAGE_HORIZONTAL_PADDING,
        agent_enablement_matrix_card, installed_capsule_btn, resource_mark_slot,
    },
};

/// Embedded MCP catalog body rendered inside the centered 1120px workbench
/// scroll stream (strictly 1–3 columns + in-flow pagination bar).
pub fn render_mcp_market_content(
    snap: &ManagementSnapshot,
    columns: usize,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let mcp = &snap.mcp;

    let mut body_col = view().w_full().flex_col().gap(px(14.0));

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
        let mut skeleton_cards = Vec::with_capacity(6);
        for _ in 0..6 {
            skeleton_cards.push(
                workbench_card(theme)
                    .p(px(14.0))
                    .gap(px(12.0))
                    .child(
                        view()
                            .w_full()
                            .flex_row()
                            .items_center()
                            .gap(px(10.0))
                            .child(skeleton_bar(Some(36.0), 36.0, theme))
                            .child(
                                view()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .flex_col()
                                    .gap(px(6.0))
                                    .child(skeleton_bar(Some(140.0), 13.0, theme))
                                    .child(skeleton_bar(Some(88.0), 10.0, theme)),
                            ),
                    )
                    .child(
                        view()
                            .w_full()
                            .flex_col()
                            .gap(px(6.0))
                            .child(skeleton_bar(None, 11.0, theme))
                            .child(skeleton_bar(Some(180.0), 11.0, theme)),
                    )
                    .into_element(),
            );
        }
        body_col = body_col.child(card_grid(skeleton_cards, columns, 14.0));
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
        let mut cards = Vec::with_capacity(mcp.market_entries.len());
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
            cards.push(render_mcp_market_card(
                entry,
                installed,
                icon_uri,
                locale,
                theme,
                bridge.clone(),
            ));
        }
        body_col = body_col.child(card_grid(cards, columns, 14.0));
    }

    // In-flow pagination directly below the card grid (eliminates bottom black void).
    if !mcp.market_entries.is_empty() || mcp.market_page > 1 {
        let effective_total = if mcp.market_has_more {
            mcp.market_total.max(mcp.market_page * MARKET_PAGE_SIZE) + MARKET_PAGE_SIZE
        } else {
            mcp.market_total.max(mcp.market_entries.len())
        };
        let total_pages = effective_total.div_ceil(MARKET_PAGE_SIZE).max(1);
        let b_page = bridge;

        let mut pager_band = view()
            .w_full()
            .mt(px(8.0))
            .pt(px(14.0))
            .border_t_1()
            .border_t_color(theme.divider_border)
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
            pager_band = pager_band.child(
                text(locale.tr(
                    "More results on the registry",
                    "注册表还有更多结果",
                    "註冊表還有更多結果",
                ))
                .text_size(px(11.0))
                .text_color(theme.fg_muted),
            );
        }
        body_col = body_col.child(pager_band);
    }

    body_col.into_element()
}

fn render_mcp_market_card(
    entry: &McpMarketEntry,
    installed: bool,
    icon_uri: Option<&str>,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let id_head = entry.id.clone();
    let b_head = bridge.clone();
    let id_body = entry.id.clone();
    let b_body = bridge.clone();
    let id_btn = entry.id.clone();
    let b_btn = bridge;

    // Header left (clickable): 36px hairline icon tile + single-line truncated title
    // + at most one compact lifecycle badge.
    let mut name_row = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(
            text(entry.name.clone())
                .text_size(px(13.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg)
                .truncate(),
        );
    if let Some((badge, tone)) = mcp_lifecycle_badge(entry.status.as_deref(), locale, theme) {
        name_row = name_row.child(status_badge(badge, tone));
    }

    let head_trigger = button()
        .on_press(move || {
            b_head.send(ManagementCommand::BeginMcpMarketInstall {
                entry_id: id_head.clone(),
            })
        })
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .bg(rgba(0x00000000))
        .child(resource_mark_slot(icon_uri, icons::plug(), 36.0, theme))
        .child(name_row);

    // Header right (sibling action button — never bubbles into card click).
    let action_btn = if installed {
        installed_capsule_btn(
            locale.tr("Installed", "已安装", "已安裝"),
            26.0,
            theme,
            move || {
                b_btn.send(ManagementCommand::BeginMcpMarketInstall {
                    entry_id: id_btn.clone(),
                })
            },
        )
    } else {
        outline_action_btn(
            locale.tr("Install", "安装", "安裝"),
            None,
            false,
            26.0,
            theme,
            move || {
                b_btn.send(ManagementCommand::BeginMcpMarketInstall {
                    entry_id: id_btn.clone(),
                })
            },
        )
    };

    let header_row = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(head_trigger)
        .child(action_btn);

    // Middle: 2-line description with generous line-height & zero vertical clipping.
    let raw_desc = entry
        .description
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let (desc_text, desc_color) = match raw_desc {
        Some(desc) => (clamp_card_summary(desc, 84), theme.fg_secondary),
        None => (
            locale
                .tr(
                    "Official registry MCP server. Click to review details before install.",
                    "官方注册表 MCP 服务器，点击查看完整命令与参数配置。",
                    "官方註冊表 MCP 伺服器，點擊檢視完整指令與參數設定。",
                )
                .to_string(),
            theme.fg_muted,
        ),
    };

    let middle_trigger = button()
        .on_press(move || {
            b_body.send(ManagementCommand::BeginMcpMarketInstall {
                entry_id: id_body.clone(),
            })
        })
        .w_full()
        .bg(rgba(0x00000000))
        .flex_col()
        .items_start()
        .child(
            view().w_full().min_h(px(40.0)).pb(px(2.0)).child(
                text(desc_text)
                    .text_size(px(12.0))
                    .line_height(px(19.0))
                    .text_color(desc_color),
            ),
        );

    // Bottom: restrained 11px single-line engineering footnote.
    let left_meta = mcp_card_origin_footnote(entry);
    let (right_meta, right_color) = mcp_card_status_footnote(entry, locale, theme);

    let mut footnote = view()
        .w_full()
        .pt(px(9.0))
        .border_t_1()
        .border_t_color(theme.divider_border)
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            text(left_meta)
                .text_size(px(11.0))
                .font_family(SharedString::from("monospace"))
                .text_color(theme.fg_muted)
                .truncate(),
        );

    if let Some(right) = right_meta {
        footnote = footnote.child(
            text(right)
                .text_size(px(11.0))
                .tabular_nums()
                .text_color(right_color)
                .flex_shrink_0(),
        );
    }

    workbench_card(theme)
        .p(px(14.0))
        .justify_between()
        .gap(px(10.0))
        .child(
            view()
                .w_full()
                .flex_col()
                .gap(px(10.0))
                .child(header_row)
                .child(middle_trigger),
        )
        .child(footnote)
        .into_element()
}

/// Compact `TRANSPORT · host/author` engineering footnote for MCP catalog cards.
pub(crate) fn mcp_card_origin_footnote(entry: &McpMarketEntry) -> String {
    let transport = i18n::mcp_transport_label(entry.transport);
    let host_or_author = entry
        .url
        .as_deref()
        .and_then(extract_url_host)
        .or_else(|| {
            entry
                .author
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .or_else(|| {
            entry
                .package_kind
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        });

    match host_or_author {
        Some(origin) => format!("{transport} · {origin}"),
        None => transport.to_string(),
    }
}

fn mcp_card_status_footnote(
    entry: &McpMarketEntry,
    locale: NshLocale,
    theme: NshTheme,
) -> (Option<String>, Hsla) {
    let required_env = entry.env.iter().filter(|e| e.required).count();
    let total_env = entry.env.len();
    if required_env > 0 {
        return (
            Some(locale.tr_fmt(
                "{n} required env",
                "需配置 {n} 项参数",
                "需設定 {n} 項參數",
                &[("n", required_env.to_string())],
            )),
            theme.warning,
        );
    }
    if total_env > 0 {
        return (
            Some(locale.tr_fmt(
                "{n} optional env",
                "{n} 项可选参数",
                "{n} 項可選參數",
                &[("n", total_env.to_string())],
            )),
            theme.fg_muted,
        );
    }
    if let Some(date) = entry.updated_at.as_deref().and_then(market_timestamp_date) {
        return (Some(date.to_string()), theme.fg_muted);
    }
    if let Some(version) = entry
        .version
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return (
            Some(format!("v{}", version.trim_start_matches('v'))),
            theme.fg_muted,
        );
    }
    (None, theme.fg_muted)
}

fn extract_url_host(raw: &str) -> Option<&str> {
    let rest = raw
        .trim()
        .strip_prefix("https://")
        .or_else(|| raw.trim().strip_prefix("http://"))?;
    let host = rest.split(['/', '?', '#']).next()?.trim();
    if host.is_empty() { None } else { Some(host) }
}

/// Centered (`max-w: 920px`) MCP Install Review page with breadcrumb back
/// navigation, external Homepage / Repository links, command/endpoint preview,
/// environment variable / header inputs, and Agent enablement matrix.
pub fn render_mcp_install_review(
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

    let mut ext_links = view().flex_row().items_center().gap(px(6.0));
    let mut has_ext_links = false;
    let homepage_url = target
        .homepage
        .as_deref()
        .filter(|u| u.starts_with("http://") || u.starts_with("https://"));
    let repo_url = target
        .repository
        .as_deref()
        .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
        .filter(|u| Some(*u) != homepage_url);

    if let Some(u) = homepage_url {
        has_ext_links = true;
        let url = u.to_string();
        let b_link = bridge.clone();
        ext_links = ext_links.child(view().tooltip(tonal_tooltip(url.clone(), theme)).child(
            ghost_btn(
                locale.tr("Homepage", "主页", "主頁"),
                Some(icons::external_link()),
                false,
                false,
                28.0,
                theme,
                move || b_link.send(ManagementCommand::OpenExternalUrl { url: url.clone() }),
            ),
        ));
    }
    if let Some(u) = repo_url {
        has_ext_links = true;
        let url = u.to_string();
        let b_link = bridge.clone();
        ext_links = ext_links.child(view().tooltip(tonal_tooltip(url.clone(), theme)).child(
            ghost_btn(
                locale.tr("Repository", "仓库", "儲存庫"),
                Some(icons::external_link()),
                false,
                false,
                28.0,
                theme,
                move || b_link.send(ManagementCommand::OpenExternalUrl { url: url.clone() }),
            ),
        ));
    }

    let b_back = bridge.clone();
    let header = view()
        .w_full()
        .flex_shrink_0()
        .pt(px(20.0))
        .pb(px(12.0))
        .child(centered_stage(
            DETAIL_STAGE_MAX_WIDTH,
            STAGE_HORIZONTAL_PADDING,
            breadcrumb_header(
                vec![
                    format!("← {}", locale.tr("MCP Servers", "MCP 服务器", "MCP 伺服器")),
                    locale
                        .tr("Browse Catalog", "浏览目录", "瀏覽目錄")
                        .to_string(),
                    target.name.clone(),
                ],
                has_ext_links.then(|| ext_links.into_element()),
                theme,
                move |idx| {
                    if idx == 0 {
                        b_back.send(ManagementCommand::CloseMcpMarket);
                    } else if idx == 1 {
                        b_back.send(ManagementCommand::CancelMcpMarketInstall);
                    }
                },
            ),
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
                            .line_height(px(18.0))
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
                    tonal_tile(theme).p(px(10.0)).child(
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
        .pb(px(28.0))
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
        .py(px(12.0))
        .bg(theme.card_surface)
        .border_t_1()
        .border_t_color(theme.divider_border)
        .child(centered_stage(
            DETAIL_STAGE_MAX_WIDTH,
            STAGE_HORIZONTAL_PADDING,
            view()
                .w_full()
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
                )),
        ));

    view()
        .size_full()
        .flex_col()
        .min_h(px(0.0))
        .min_w(px(0.0))
        .child(header)
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .child(centered_stage(
                    DETAIL_STAGE_MAX_WIDTH,
                    STAGE_HORIZONTAL_PADDING,
                    body,
                )),
        )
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
