//! MCP registry discovery catalog (curated section grouping on browse, flat
//! 1–3 column zero-overlap cards, in-flow pagination) and open-canvas detail /
//! install review page (hero, 4-column facts strip, asymmetric 2-column config
//! & prerequisites inspector, and 3-card related recommendations strip).

use std::collections::BTreeSet;
use std::sync::Arc;

use nsh_base::button;
use nsh_core::prelude::*;
use vibex_core::{MarketEnvTarget, McpMarketEntry, McpServerTransportKind};
use vibex_nsh_ui::{
    FactItem, NshLocale, NshTheme, accent_cta_btn, callout_banner, card_grid, card_grid_columns,
    centered_stage, clamp_card_summary, empty_state, facts_strip, ghost_btn, icons, muted_pill,
    outline_action_btn, pagination_bar, quiet_back_btn, secondary_btn, secret_field, section_card,
    section_heading, see_all_btn, status_badge, text_field, tonal_tile, tonal_tooltip,
    workbench_card,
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
        agent_enablement_matrix_card, asymmetric_detail_columns, card_summary_text,
        catalog_card_frame, catalog_card_skeleton, catalog_identity_tile, detail_hero_header,
        facts_agents_summary, inspector_card, inspector_note_row, quiet_installed_indicator,
    },
};

const PREVIEW_SECTION_LIMIT: usize = 6;

/// Embedded MCP discovery catalog rendered inside the centered `1024px` stage.
pub fn render_mcp_market_content(
    snap: &ManagementSnapshot,
    local: McpLocalState,
    columns: usize,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let mcp = &snap.mcp;

    let mut body_col = view().w_full().flex_col().gap(px(24.0));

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
        let skeletons: Vec<AnyElement> = (0..6).map(|_| catalog_card_skeleton(theme)).collect();
        body_col = body_col.child(card_grid(skeletons, columns, 12.0));
        return body_col.into_element();
    }

    if mcp.market_entries.is_empty() {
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
        return body_col.into_element();
    }

    let is_default_browse = mcp.market_page == 1
        && mcp.market_transport.is_none()
        && local.market_query.get_untracked().trim().is_empty();

    let snap_for_body = snap.clone();
    let bridge_for_body = bridge.clone();
    let catalog_view = dynamic(move || {
        let expanded = local.market_expanded_group.get();
        let entries = &snap_for_body.mcp.market_entries;

        if !is_default_browse || entries.len() <= PREVIEW_SECTION_LIMIT {
            let cards = build_mcp_cards(
                entries.iter().collect::<Vec<_>>(),
                &snap_for_body,
                locale,
                theme,
                bridge_for_body.clone(),
            );
            return card_grid(cards, columns, 12.0).into_element();
        }

        let (featured, remote_rest, local_rest) = partition_mcp_catalog_sections(entries);

        // Inline expanded "See all" mode for one group
        if let Some(group_key) = expanded {
            let (title, group_entries): (&str, Vec<&McpMarketEntry>) = match group_key {
                "remote" => (
                    locale.tr(
                        "Remote services (HTTP / SSE)",
                        "远程服务（HTTP / SSE）",
                        "遠端服務（HTTP / SSE）",
                    ),
                    remote_rest,
                ),
                "local" => (
                    locale.tr(
                        "Local tools (stdio)",
                        "本地工具（stdio）",
                        "本機工具（stdio）",
                    ),
                    local_rest,
                ),
                _ => (locale.tr("Directory", "更多目录", "更多目錄"), {
                    let mut all = remote_rest;
                    all.extend(local_rest);
                    all
                }),
            };
            let count_str = group_entries.len().to_string();
            let cards = build_mcp_cards(
                group_entries,
                &snap_for_body,
                locale,
                theme,
                bridge_for_body.clone(),
            );
            return view()
                .w_full()
                .flex_col()
                .gap(px(14.0))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .child(quiet_back_btn(
                            locale.tr("Discover", "发现", "探索"),
                            theme,
                            move || local.market_expanded_group.set(None),
                        )),
                )
                .child(section_heading(title, Some(count_str), None, None, theme))
                .child(card_grid(cards, columns, 12.0))
                .into_element();
        }

        let mut sections = view().w_full().flex_col().gap(px(28.0));

        if !featured.is_empty() {
            let cards = build_mcp_cards(
                featured,
                &snap_for_body,
                locale,
                theme,
                bridge_for_body.clone(),
            );
            sections = sections.child(
                view()
                    .w_full()
                    .flex_col()
                    .gap(px(12.0))
                    .child(section_heading(
                        locale.tr("Featured", "精选推荐", "精選推薦"),
                        None,
                        Some(
                            locale
                                .tr(
                                    "Highlights from the official MCP registry",
                                    "来自官方 MCP 注册表的热门与精选服务",
                                    "來自官方 MCP 註冊表的熱門與精選服務",
                                )
                                .to_string(),
                        ),
                        None,
                        theme,
                    ))
                    .child(card_grid(cards, columns, 12.0)),
            );
        }

        let has_both = !remote_rest.is_empty() && !local_rest.is_empty();
        if has_both {
            let remote_total = remote_rest.len();
            let remote_more = (remote_total > PREVIEW_SECTION_LIMIT).then(|| {
                see_all_btn(
                    locale.tr("See all", "查看全部", "查看全部"),
                    theme,
                    move || {
                        local.market_expanded_group.set(Some("remote"));
                    },
                )
            });
            let remote_cards = build_mcp_cards(
                remote_rest
                    .into_iter()
                    .take(PREVIEW_SECTION_LIMIT)
                    .collect(),
                &snap_for_body,
                locale,
                theme,
                bridge_for_body.clone(),
            );
            sections = sections.child(
                view()
                    .w_full()
                    .flex_col()
                    .gap(px(12.0))
                    .child(section_heading(
                        locale.tr("Remote services", "远程服务", "遠端服務"),
                        Some(remote_total.to_string()),
                        None,
                        remote_more,
                        theme,
                    ))
                    .child(card_grid(remote_cards, columns, 12.0)),
            );

            let local_total = local_rest.len();
            let local_more = (local_total > PREVIEW_SECTION_LIMIT).then(|| {
                see_all_btn(
                    locale.tr("See all", "查看全部", "查看全部"),
                    theme,
                    move || {
                        local.market_expanded_group.set(Some("local"));
                    },
                )
            });
            let local_cards = build_mcp_cards(
                local_rest.into_iter().take(PREVIEW_SECTION_LIMIT).collect(),
                &snap_for_body,
                locale,
                theme,
                bridge_for_body.clone(),
            );
            sections = sections.child(
                view()
                    .w_full()
                    .flex_col()
                    .gap(px(12.0))
                    .child(section_heading(
                        locale.tr("Local tools", "本地工具", "本機工具"),
                        Some(local_total.to_string()),
                        None,
                        local_more,
                        theme,
                    ))
                    .child(card_grid(local_cards, columns, 12.0)),
            );
        } else {
            let mut rest = remote_rest;
            rest.extend(local_rest);
            if !rest.is_empty() {
                let rest_total = rest.len();
                let cards =
                    build_mcp_cards(rest, &snap_for_body, locale, theme, bridge_for_body.clone());
                sections = sections.child(
                    view()
                        .w_full()
                        .flex_col()
                        .gap(px(12.0))
                        .child(section_heading(
                            locale.tr("More from registry", "更多目录", "更多目錄"),
                            Some(rest_total.to_string()),
                            None,
                            None,
                            theme,
                        ))
                        .child(card_grid(cards, columns, 12.0)),
                );
            }
        }

        sections.into_element()
    });

    body_col = body_col.child(catalog_view);

    // In-flow pagination directly below the catalog
    if !mcp.market_entries.is_empty() || mcp.market_page > 1 {
        let effective_total = if mcp.market_has_more {
            mcp.market_total.max(mcp.market_page * MARKET_PAGE_SIZE) + MARKET_PAGE_SIZE
        } else {
            mcp.market_total.max(mcp.market_entries.len())
        };
        let total_pages = effective_total.div_ceil(MARKET_PAGE_SIZE).max(1);
        let b_page = bridge.clone();

        let mut pager_band = view()
            .w_full()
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
                move |page| {
                    local.market_expanded_group.set(None);
                    b_page.send(ManagementCommand::SetMcpMarketPage { page });
                },
            ));

        if mcp.market_has_more {
            pager_band = pager_band.child(
                text(locale.tr(
                    "More results on the registry",
                    "注册表还有更多结果",
                    "註冊表還有更多結果",
                ))
                .text_size(px(11.5))
                .text_color(theme.fg_muted),
            );
        }
        body_col = body_col.child(pager_band);
    }

    // Quiet bottom manual escape hatch
    let b_new = bridge.clone();
    let b_imp = bridge;
    let footer_cta = view()
        .w_full()
        .px(px(14.0))
        .py(px(11.0))
        .rounded(px(11.0))
        .bg(theme.card_surface)
        .border_1()
        .border_color(theme.card_border)
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            text(locale.tr(
                "Need a private or custom MCP endpoint?",
                "需要接入私有或自定义 MCP 服务器？",
                "需要接入私有或自訂 MCP 伺服器？",
            ))
            .text_size(px(12.5))
            .text_color(theme.fg_muted),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(ghost_btn(
                    locale.tr("Import local", "导入本地配置", "匯入本機設定"),
                    None,
                    false,
                    false,
                    26.0,
                    theme,
                    move || b_imp.send(ManagementCommand::OpenMcpImport),
                ))
                .child(secondary_btn(
                    locale.tr("Add manually", "手动添加", "手動新增"),
                    Some(icons::plus()),
                    false,
                    false,
                    26.0,
                    theme,
                    move || b_new.send(ManagementCommand::OpenMcpEditor { server_id: None }),
                )),
        );

    body_col.child(footer_cta).into_element()
}

fn partition_mcp_catalog_sections(
    entries: &[McpMarketEntry],
) -> (
    Vec<&McpMarketEntry>,
    Vec<&McpMarketEntry>,
    Vec<&McpMarketEntry>,
) {
    let mut scored: Vec<(usize, u8, &McpMarketEntry)> = entries
        .iter()
        .enumerate()
        .map(|(idx, entry)| {
            let mut score = 0u8;
            let active = !matches!(
                entry
                    .status
                    .as_deref()
                    .map(|s| s.to_ascii_lowercase())
                    .as_deref(),
                Some("deprecated") | Some("deleted")
            );
            if active {
                score += 4;
            }
            if entry
                .icon_url
                .as_deref()
                .is_some_and(|u| !u.trim().is_empty())
            {
                score += 3;
            }
            if entry
                .description
                .as_deref()
                .is_some_and(|d| d.trim().len() >= 18)
            {
                score += 2;
            }
            if entry.repository.is_some() || entry.homepage.is_some() {
                score += 1;
            }
            (idx, score, entry)
        })
        .collect();

    scored.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    let featured: Vec<&McpMarketEntry> = scored
        .into_iter()
        .take(PREVIEW_SECTION_LIMIT)
        .map(|(_, _, e)| e)
        .collect();
    let featured_ids: BTreeSet<&str> = featured.iter().map(|e| e.id.as_str()).collect();

    let mut remote_rest = Vec::new();
    let mut local_rest = Vec::new();
    for entry in entries {
        if featured_ids.contains(entry.id.as_str()) {
            continue;
        }
        if entry.transport == McpServerTransportKind::Stdio {
            local_rest.push(entry);
        } else {
            remote_rest.push(entry);
        }
    }

    (featured, remote_rest, local_rest)
}

fn build_mcp_cards(
    entries: Vec<&McpMarketEntry>,
    snap: &ManagementSnapshot,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> Vec<AnyElement> {
    let mcp = &snap.mcp;
    entries
        .into_iter()
        .map(|entry| {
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
            render_mcp_market_card(entry, installed, icon_uri, locale, theme, bridge.clone())
        })
        .collect()
}

fn render_mcp_market_card(
    entry: &McpMarketEntry,
    installed: bool,
    icon_uri: Option<&str>,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let id_open = entry.id.clone();
    let b_open = bridge.clone();
    let id_btn = entry.id.clone();
    let b_btn = bridge;

    let title_badge = mcp_lifecycle_badge(entry.status.as_deref(), locale, theme)
        .map(|(label, tone)| status_badge(label, tone).into_element());

    let action_btn = if installed {
        quiet_installed_indicator(
            locale.tr("Installed", "已安装", "已安裝"),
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

    let raw_desc = entry
        .description
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let (desc_str, muted) = match raw_desc {
        Some(d) => (d.to_string(), false),
        None => (
            locale
                .tr(
                    "Official registry MCP server. Open to review transport and parameters.",
                    "官方注册表 MCP 服务器，点击查看运行方式与所需配置。",
                    "官方註冊表 MCP 伺服器，點擊檢視執行方式與所需設定。",
                )
                .to_string(),
            true,
        ),
    };

    let subtitle = mcp_card_origin_footnote(entry);
    let icon = catalog_identity_tile(&entry.id, &entry.name, icon_uri, icons::plug(), 40.0, theme)
        .into_element();

    let body = card_summary_text(&desc_str, muted, theme);

    catalog_card_frame(
        icon,
        entry.name.clone(),
        title_badge,
        subtitle,
        action_btn,
        body,
        theme,
        move || {
            b_open.send(ManagementCommand::BeginMcpMarketInstall {
                entry_id: id_open.clone(),
            })
        },
    )
}

/// Compact `TRANSPORT · host/author` subtitle for MCP catalog cards.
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

fn extract_url_host(raw: &str) -> Option<&str> {
    let rest = raw
        .trim()
        .strip_prefix("https://")
        .or_else(|| raw.trim().strip_prefix("http://"))?;
    let host = rest.split(['/', '?', '#']).next()?.trim();
    if host.is_empty() { None } else { Some(host) }
}

/// Open-canvas (`1024px` stage) MCP Catalog Detail & Install Review page:
/// - `< Discover` back link
/// - Hero (`56px` tile + title + publisher/type + summary + right accent Install CTA)
/// - Hairline-divided 4-column facts strip (Works with, Runs, Parameters, Version/Updated)
/// - Asymmetric 2-column body (left: About, transport/env configuration, Agent matrix;
///   right: "Before you install" & "Publisher" inspector cards)
/// - Bottom 3-card Related strip
pub fn render_mcp_install_review(
    snap: &ManagementSnapshot,
    target: McpMarketEntry,
    local: McpLocalState,
    workbench_width: f32,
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
    let inner_width =
        (workbench_width.min(DETAIL_STAGE_MAX_WIDTH) - STAGE_HORIZONTAL_PADDING * 2.0).max(0.0);
    let columns = card_grid_columns(inner_width);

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

    let required_keys: Vec<String> = target
        .env
        .iter()
        .filter(|e| e.required)
        .map(|e| e.name.clone())
        .collect();
    let required_count = required_keys.len();

    let b_confirm = bridge.clone();
    let trigger_install: Arc<dyn Fn()> = Arc::new(move || {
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
    });

    let install_label = if installed {
        locale.tr("Reinstall", "重新安装", "重新安裝")
    } else {
        locale.tr("Install", "安装", "安裝")
    };
    let on_hero_install = trigger_install.clone();
    let install_cta = accent_cta_btn(install_label, None, busy, 32.0, theme, move || {
        on_hero_install();
    });

    let mut meta_parts = Vec::new();
    if let Some(author) = target
        .author
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        meta_parts.push(author.to_string());
    } else if let Some(host) = target.url.as_deref().and_then(extract_url_host) {
        meta_parts.push(host.to_string());
    }
    meta_parts.push(format!(
        "MCP · {}",
        i18n::mcp_transport_label(target.transport)
    ));

    let title_badge = mcp_lifecycle_badge(target.status.as_deref(), locale, theme)
        .map(|(label, tone)| status_badge(label, tone).into_element());

    let hero = detail_hero_header(
        catalog_identity_tile(
            &target.id,
            &target.name,
            icon_uri,
            icons::plug(),
            56.0,
            theme,
        )
        .into_element(),
        target.name.clone(),
        title_badge,
        Some(meta_parts.join(" · ")),
        target
            .description
            .as_deref()
            .map(|d| clamp_card_summary(d, 220)),
        vec![install_cta],
        theme,
    );

    // 4-Column Facts Strip
    let agents_for_fact = snap.agents.clone();
    let agents_fact_value = dynamic(move || {
        let selected: Vec<String> = local.install_agents.get().into_iter().collect();
        facts_agents_summary(&selected, &agents_for_fact, locale, theme)
    });

    let runs_fact = target
        .url
        .as_deref()
        .and_then(extract_url_host)
        .map(str::to_string)
        .or_else(|| {
            target
                .command
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|cmd| format!("stdio · {cmd}"))
        })
        .unwrap_or_else(|| i18n::mcp_transport_label(target.transport).to_string());

    let version_fact = target
        .version
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|v| format!("v{}", v.trim_start_matches('v')))
        .unwrap_or_else(|| "—".to_string());

    let updated_fact = target
        .updated_at
        .as_deref()
        .and_then(market_timestamp_date)
        .map(str::to_string)
        .unwrap_or_else(|| "—".to_string());

    let facts = facts_strip(
        vec![
            FactItem::custom(
                locale.tr("Works with", "适用于", "適用於"),
                agents_fact_value,
            ),
            FactItem::text(
                locale.tr("Runs via", "运行方式", "執行方式"),
                runs_fact,
                true,
                theme,
            ),
            FactItem::text(
                locale.tr("Version", "版本", "版本"),
                version_fact,
                true,
                theme,
            ),
            FactItem::text(
                locale.tr("Updated", "更新于", "更新於"),
                updated_fact,
                false,
                theme,
            ),
        ],
        theme,
    );

    // Left main column: error slot + About + Runtime & Required Config + Agent Matrix
    let error_slot = dynamic(move || {
        if let Some(err) = local.install_error.get() {
            callout_banner(icons::alert_triangle(), err, theme.danger, None, theme)
        } else {
            view().size(px(0.0)).into_element()
        }
    });

    let mut main_col = view().w_full().flex_col().gap(px(20.0)).child(error_slot);

    if let Some(desc) = target
        .description
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        main_col = main_col.child(
            view()
                .w_full()
                .flex_col()
                .gap(px(8.0))
                .child(section_heading(
                    locale.tr("Overview", "简介", "簡介"),
                    None,
                    None,
                    None,
                    theme,
                ))
                .child(
                    text(desc.to_string())
                        .text_size(px(13.5))
                        .line_height(px(21.0))
                        .text_color(theme.fg_secondary),
                ),
        );
    }

    let cmd_preview = mcp_market_command_preview(&target);
    let mut config_children: Vec<AnyElement> = Vec::new();
    if !cmd_preview.is_empty() {
        let transport_title = match target.transport {
            McpServerTransportKind::Stdio => locale.tr(
                "Local stdio command",
                "通过本地 stdio 进程启动",
                "透過本機 stdio 處理程序啟動",
            ),
            McpServerTransportKind::Http => locale.tr(
                "Streamable HTTP endpoint",
                "通过 HTTP 端点连接",
                "透過 HTTP 端點連線",
            ),
            McpServerTransportKind::Sse => locale.tr(
                "Server-Sent Events endpoint",
                "通过 SSE 端点连接",
                "透過 SSE 端點連線",
            ),
        };
        config_children.push(
            view()
                .w_full()
                .px(px(10.0))
                .py(px(8.0))
                .flex_col()
                .gap(px(6.0))
                .child(
                    text(transport_title)
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg),
                )
                .child(
                    tonal_tile(theme).px(px(10.0)).py(px(8.0)).child(
                        text(cmd_preview)
                            .text_size(px(12.0))
                            .font_family(SharedString::from("monospace"))
                            .text_color(theme.fg_secondary),
                    ),
                )
                .into_element(),
        );
    }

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
            .px(px(10.0))
            .py(px(6.0))
            .flex_col()
            .gap(px(5.0))
            .child(label_row)
            .child(control);
        if let Some(desc) = req.description.as_deref().filter(|s| !s.trim().is_empty()) {
            row = row.child(
                text(desc.to_string())
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted),
            );
        }
        config_children.push(row.into_element());
    }

    if !config_children.is_empty() {
        main_col = main_col.child(section_card(
            Some(locale.tr(
                "How it runs and required setup",
                "运行方式和所需配置",
                "執行方式與所需設定",
            )),
            None,
            None,
            config_children,
            theme,
        ));
    }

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
    main_col = main_col.child(matrix_slot);

    if !target.env.is_empty() {
        let b_cancel = bridge.clone();
        let on_bottom_install = trigger_install;
        main_col = main_col.child(
            view()
                .w_full()
                .pt(px(4.0))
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
                .child(accent_cta_btn(
                    install_label,
                    None,
                    busy,
                    32.0,
                    theme,
                    move || on_bottom_install(),
                )),
        );
    }

    // Right inspector sidebar: "Before you install" + "Publisher & Links"
    let mut prereq_rows: Vec<AnyElement> = Vec::new();
    if required_count > 0 {
        prereq_rows.push(inspector_note_row(
            icons::key_round(),
            theme.warning,
            locale.tr_fmt(
                "{n} required parameters",
                "需要填写 {n} 项必填参数",
                "需要填寫 {n} 項必填參數",
                &[("n", required_count.to_string())],
            ),
            locale.tr(
                "Fill in the credentials or environment values on the left before installing.",
                "安装前请在左侧填写所需的密钥或环境变量，凭据仅保存在本机。",
                "安裝前請在左側填寫所需的金鑰或環境變數，憑證僅儲存在本機。",
            ),
            theme,
        ));
    } else {
        prereq_rows.push(inspector_note_row(
            icons::check_circle(),
            theme.success,
            locale.tr("Ready out of the box", "无需额外密钥", "無需額外金鑰"),
            locale.tr(
                "No mandatory credentials are required to install this server.",
                "该服务器无必填凭据参数，确认启用 Agent 后即可直接安装。",
                "該伺服器無必填憑證參數，確認啟用 Agent 後即可直接安裝。",
            ),
            theme,
        ));
    }

    if target.transport == McpServerTransportKind::Stdio {
        prereq_rows.push(inspector_note_row(
            icons::terminal(),
            theme.fg_muted,
            locale.tr("Runs on this computer", "在本机运行", "在本機執行"),
            locale.tr(
                "Starts a local stdio command when used by an enabled agent.",
                "启用后会按需在本机启动 stdio 子进程并向 Agent 提供工具。",
                "啟用後會依需求在本機啟動 stdio 子處理程序並向 Agent 提供工具。",
            ),
            theme,
        ));
    } else {
        let host = target
            .url
            .as_deref()
            .and_then(extract_url_host)
            .unwrap_or("remote server");
        prereq_rows.push(inspector_note_row(
            icons::globe(),
            theme.info,
            locale.tr("Connects remotely", "不在本机运行", "不在本機執行"),
            locale.tr_fmt(
                "Agents connect to {host} over remote MCP transport.",
                "Agent 将通过远程 MCP 协议连接 {host}。",
                "Agent 將透過遠端 MCP 協定連線 {host}。",
                &[("host", host.to_string())],
            ),
            theme,
        ));
    }

    let mut side_col = view()
        .w_full()
        .flex_col()
        .gap(px(14.0))
        .child(inspector_card(
            locale.tr("Before you install", "安装前须知", "安裝前須知"),
            prereq_rows,
            theme,
        ));

    // Publisher & Links box
    let publisher_name = target
        .author
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| target.url.as_deref().and_then(extract_url_host))
        .unwrap_or("Official Registry");

    let mut pub_rows: Vec<AnyElement> = vec![
        view()
            .w_full()
            .py(px(6.0))
            .flex_col()
            .gap(px(2.0))
            .child(
                text(publisher_name.to_string())
                    .text_size(px(13.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg)
                    .truncate(),
            )
            .child(
                text(target.id.clone())
                    .text_size(px(11.0))
                    .font_family(SharedString::from("monospace"))
                    .text_color(theme.fg_muted)
                    .truncate(),
            )
            .into_element(),
    ];

    let homepage_url = target
        .homepage
        .as_deref()
        .filter(|u| u.starts_with("http://") || u.starts_with("https://"));
    let repo_url = target
        .repository
        .as_deref()
        .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
        .filter(|u| Some(*u) != homepage_url);

    if homepage_url.is_some() || repo_url.is_some() {
        let mut link_col = view().w_full().pt(px(6.0)).flex_col().gap(px(4.0));
        if let Some(u) = homepage_url {
            let url = u.to_string();
            let tip = url.clone();
            let b_link = bridge.clone();
            link_col = link_col.child(view().tooltip(tonal_tooltip(tip, theme)).child(ghost_btn(
                locale.tr("Homepage", "项目主页", "專案主頁"),
                Some(icons::external_link()),
                false,
                false,
                28.0,
                theme,
                move || b_link.send(ManagementCommand::OpenExternalUrl { url: url.clone() }),
            )));
        }
        if let Some(u) = repo_url {
            let url = u.to_string();
            let tip = url.clone();
            let b_link = bridge.clone();
            link_col = link_col.child(view().tooltip(tonal_tooltip(tip, theme)).child(ghost_btn(
                locale.tr("Source code", "源代码", "原始碼"),
                Some(icons::external_link()),
                false,
                false,
                28.0,
                theme,
                move || b_link.send(ManagementCommand::OpenExternalUrl { url: url.clone() }),
            )));
        }
        pub_rows.push(link_col.into_element());
    }

    side_col = side_col.child(inspector_card(
        locale.tr("Publisher", "发布者", "發布者"),
        pub_rows,
        theme,
    ));

    // Related items strip (up to 3 peer entries from the loaded registry)
    let related: Vec<&McpMarketEntry> = pick_related_mcp_entries(&snap.mcp.market_entries, &target);
    let related_section = (!related.is_empty()).then(|| {
        let cards = build_mcp_cards(related, snap, locale, theme, bridge.clone());
        view()
            .w_full()
            .pt(px(12.0))
            .flex_col()
            .gap(px(12.0))
            .child(section_heading(
                locale.tr("More in this catalog", "同类推荐", "同類推薦"),
                None,
                None,
                None,
                theme,
            ))
            .child(card_grid(cards, columns, 12.0))
    });

    let b_back = bridge;
    let stage = view()
        .w_full()
        .pt(px(24.0))
        .pb(px(56.0))
        .flex_col()
        .gap(px(20.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .child(quiet_back_btn(
                    locale.tr("Discover", "发现", "探索"),
                    theme,
                    move || b_back.send(ManagementCommand::CancelMcpMarketInstall),
                )),
        )
        .child(hero)
        .child(facts)
        .child(asymmetric_detail_columns(
            inner_width,
            main_col.into_element(),
            side_col.into_element(),
        ))
        .children(related_section);

    // Ensure workbench_card + button symbols remain wired for card primitives
    let _ = (workbench_card, button);

    scroll()
        .size_full()
        .min_h(px(0.0))
        .w_full()
        .child(centered_stage(
            DETAIL_STAGE_MAX_WIDTH,
            STAGE_HORIZONTAL_PADDING,
            stage,
        ))
        .into_element()
}

fn pick_related_mcp_entries<'a>(
    entries: &'a [McpMarketEntry],
    target: &McpMarketEntry,
) -> Vec<&'a McpMarketEntry> {
    let mut peers: Vec<(u8, &'a McpMarketEntry)> = entries
        .iter()
        .filter(|e| e.id != target.id)
        .map(|e| {
            let mut score = 0u8;
            if target.author.is_some() && e.author == target.author {
                score += 3;
            }
            if e.transport == target.transport {
                score += 2;
            }
            if e.description
                .as_deref()
                .is_some_and(|d| !d.trim().is_empty())
            {
                score += 1;
            }
            (score, e)
        })
        .collect();
    peers.sort_by_key(|a| std::cmp::Reverse(a.0));
    peers.into_iter().take(3).map(|(_, e)| e).collect()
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
