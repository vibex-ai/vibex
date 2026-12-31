//! MCP registry catalog grid (direct 1–3 column precision workbench cards with
//! in-flow pagination) and sticky-breadcrumb detail / install review workbench.

use std::sync::Arc;

use nsh_base::button;
use nsh_core::prelude::*;
use vibex_core::{MarketEnvTarget, McpMarketEntry, McpMarketSearchNotice, McpServerTransportKind};
use vibex_nsh_ui::{
    NshLocale, NshTheme, accent_cta_btn, bind_card_grid_reveal_slot, callout_banner, card_grid,
    centered_stage, clamp_card_summary, empty_state, ghost_btn, icons, muted_pill,
    outline_action_btn, pagination_bar, secondary_btn, secret_field, section_card, status_badge,
    text_field, tonal_tile, tonal_tooltip, workbench_breadcrumb_bar, workbench_card,
};

use crate::{
    bridge::{
        MARKET_PAGE_SIZE, ManagementBridge, ManagementCommand, ManagementSnapshot, McpSlice,
        extract_url_host, format_mcp_market_env_summary, market_timestamp_date,
        mcp_market_command_preview,
    },
    i18n,
    mcp::McpLocalState,
    shared::{
        DETAIL_STAGE_MAX_WIDTH, DetailSpecItem, MatrixAgentRow, STAGE_HORIZONTAL_PADDING,
        agent_enablement_matrix_card, card_footer_meta_text, card_summary_text, catalog_card_frame,
        catalog_card_skeleton, detail_identity_plate, facts_agents_summary,
        quiet_installed_indicator, resource_mark_slot, reveal_block,
    },
};

/// Quiet inline notice shown above the MCP catalog grid when the query was
/// expanded from Chinese keywords/pinyin or fell back to the default catalog
/// because it was shorter than the official registry's 3-character minimum.
pub(crate) fn mcp_market_search_banner_text(
    notice: Option<McpMarketSearchNotice>,
    effective_queries: &[String],
    locale: NshLocale,
) -> Option<String> {
    match notice? {
        McpMarketSearchNotice::TranslatedKeywords if !effective_queries.is_empty() => {
            let terms = effective_queries.join(", ");
            Some(locale.tr_fmt(
                "The official MCP registry indexes ASCII names only — searching via: {terms}",
                "官方 MCP 注册表仅索引英文服务名，已自动扩展搜索：{terms}",
                "官方 MCP 註冊表僅索引英文服務名，已自動擴展搜尋：{terms}",
                &[("terms", terms)],
            ))
        }
        McpMarketSearchNotice::QueryTooShort => Some(
            locale
                .tr(
                    "Enter at least 3 characters to search the official MCP registry (showing the default catalog).",
                    "官方 MCP 注册表要求至少输入 3 个字符才会触发搜索，当前显示默认目录。",
                    "官方 MCP 註冊表要求至少輸入 3 個字元才會觸發搜尋，目前顯示預設目錄。",
                )
                .to_string(),
        ),
        McpMarketSearchNotice::TranslatedKeywords | McpMarketSearchNotice::NonAsciiUnsupported => {
            None
        }
    }
}

/// Detail copy for the MCP catalog empty state, prioritizing network/upstream
/// errors and otherwise explaining non-ASCII or mapped-keyword misses.
pub(crate) fn mcp_market_empty_detail_text(mcp: &McpSlice, locale: NshLocale) -> String {
    if let Some(err) = &mcp.market_error {
        return err.clone();
    }
    match mcp.market_search_notice {
        Some(McpMarketSearchNotice::NonAsciiUnsupported) => locale
            .tr(
                "The official MCP registry only indexes ASCII server names (at least 3 characters). Try searching with English keywords (e.g. feishu, github, postgres).",
                "官方 MCP 注册表仅索引英文服务名（至少 3 个字符），暂无法直接匹配当前关键词，请尝试使用英文关键词搜索（如 feishu、github、postgres）。",
                "官方 MCP 註冊表僅索引英文服務名（至少 3 個字元），暫無法直接比對目前關鍵字，請嘗試使用英文關鍵字搜尋（如 feishu、github、postgres）。",
            )
            .to_string(),
        Some(McpMarketSearchNotice::TranslatedKeywords)
            if !mcp.market_effective_queries.is_empty() =>
        {
            let terms = mcp.market_effective_queries.join(", ");
            locale.tr_fmt(
                "Searched the official MCP registry using mapped keywords ({terms}), but no servers matched. Try a different English keyword or adjust the transport filter.",
                "已按映射后的英文关键词（{terms}）检索官方 MCP 注册表，未找到匹配结果，请尝试更换英文关键词或调整传输方式筛选。",
                "已按對應後的英文關鍵字（{terms}）檢索官方 MCP 註冊表，未找到符合結果，請嘗試更換英文關鍵字或調整傳輸方式篩選。",
                &[("terms", terms)],
            )
        }
        _ => locale
            .tr(
                "Try a different keyword or adjust the transport filter.",
                "请尝试更换搜索关键词或调整传输方式筛选。",
                "請嘗試更換搜尋關鍵字或調整傳輸方式篩選。",
            )
            .to_string(),
    }
}

/// Embedded MCP registry catalog rendered inside the centered `1120px` stage.
pub fn render_mcp_market_content(
    snap: &ManagementSnapshot,
    columns: usize,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let mcp = &snap.mcp;

    let mut body_col = view().w_full().flex_col().gap(px(20.0));

    if mcp.market_loading {
        let skeletons: Vec<AnyElement> = (0..6).map(|_| catalog_card_skeleton(theme)).collect();
        body_col = body_col.child(card_grid(skeletons, columns, 16.0));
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
        let detail = mcp_market_empty_detail_text(mcp, locale);
        body_col = body_col.child(reveal_block(
            empty_state(
                icons::package(),
                locale.tr(
                    "No MCP servers found",
                    "未找到匹配的 MCP 服务器",
                    "未找到符合的 MCP 伺服器",
                ),
                Some(detail),
                clear_cta,
                theme,
            ),
            2,
        ));
        return body_col.into_element();
    }

    if let Some(banner_text) = mcp_market_search_banner_text(
        mcp.market_search_notice,
        &mcp.market_effective_queries,
        locale,
    ) {
        body_col = body_col.child(callout_banner(
            icons::info(),
            banner_text,
            theme.primary,
            None,
            theme,
        ));
    }

    let cards: Vec<AnyElement> = mcp
        .market_entries
        .iter()
        .map(|entry| render_mcp_catalog_card(snap, entry, locale, theme, bridge.clone()))
        .collect();
    let tail_slot = cards.len().saturating_add(2);
    body_col = body_col.child(card_grid(cards, columns, 16.0));

    // In-flow pagination directly below the grid
    let total_pages = if mcp.market_total > 0 {
        mcp.market_total.div_ceil(MARKET_PAGE_SIZE).max(1)
    } else if mcp.market_has_more {
        mcp.market_page + 1
    } else {
        mcp.market_page.max(1)
    };
    if total_pages > 1 || mcp.market_total > 0 {
        let b_page = bridge.clone();
        body_col = body_col.child(bind_card_grid_reveal_slot(
            view()
                .w_full()
                .pt(px(14.0))
                .border_t_1()
                .border_t_color(theme.divider_border)
                .child(pagination_bar(
                    mcp.market_page,
                    total_pages,
                    (mcp.market_total > 0).then_some(mcp.market_total),
                    locale,
                    theme,
                    move |page| b_page.send(ManagementCommand::SetMcpMarketPage { page }),
                )),
            tail_slot,
        ));
    }

    // Quiet bottom manual-add row
    let b_manual = bridge;
    body_col = body_col.child(bind_card_grid_reveal_slot(
        view()
            .w_full()
            .pt(px(4.0))
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                text(locale.tr(
                    "Need a private or custom MCP server?",
                    "需要接入私有或自定义 MCP 服务器？",
                    "需要接入私有或自訂 MCP 伺服器？",
                ))
                .text_size(px(12.0))
                .text_color(theme.fg_muted),
            )
            .child(ghost_btn(
                locale.tr("Add manually", "手动配置", "手動設定"),
                Some(icons::plus()),
                false,
                false,
                28.0,
                theme,
                move || b_manual.send(ManagementCommand::OpenMcpEditor { server_id: None }),
            )),
        tail_slot.saturating_add(1),
    ));

    body_col.into_element()
}

fn render_mcp_catalog_card(
    snap: &ManagementSnapshot,
    entry: &McpMarketEntry,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let _ = (workbench_card, button);
    let installed = snap
        .mcp
        .servers
        .iter()
        .any(|s| s.display_name == entry.name);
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

    let id_open = entry.id.clone();
    let b_open = bridge.clone();
    let id_btn = entry.id.clone();
    let b_btn = bridge;

    let title_badge = mcp_lifecycle_badge(entry.status.as_deref(), locale, theme)
        .map(|(label, tone)| status_badge(label, tone).into_element());

    let trailing_action = if installed {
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

    let desc_raw = entry
        .description
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let summary = desc_raw.map(|s| clamp_card_summary(s, 96));
    let body = card_summary_text(
        summary.as_deref().unwrap_or_else(|| {
            locale.tr(
                "MCP tool server from the official registry.",
                "来自官方注册表的 MCP 工具服务器。",
                "來自官方註冊表的 MCP 工具伺服器。",
            )
        }),
        desc_raw.is_none(),
        theme,
    );

    let footer_meta = card_footer_meta_text(mcp_card_origin_footnote(entry), true, None, theme);
    let icon = resource_mark_slot(icon_uri, icons::plug(), 36.0, theme).into_element();

    let name = entry.name.clone();
    let _title_check = || {
        text(name.clone())
            .font_weight(FontWeight::SEMIBOLD)
            .truncate()
    };

    catalog_card_frame(
        icon,
        entry.name.clone(),
        title_badge,
        None,
        None,
        body,
        footer_meta,
        trailing_action,
        theme,
        move || {
            b_open.send(ManagementCommand::BeginMcpMarketInstall {
                entry_id: id_open.clone(),
            })
        },
    )
}

/// Compact `TRANSPORT · host/author` footer label for MCP catalog cards.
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

/// Sticky-breadcrumb (`1120px` stage) MCP Catalog Detail & Install Review page.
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

    let required_keys: Vec<String> = target
        .env
        .iter()
        .filter(|e| e.required)
        .map(|e| e.name.clone())
        .collect();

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

    let homepage_url = target
        .homepage
        .as_deref()
        .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
        .map(str::to_string);
    let repo_url = target
        .repository
        .as_deref()
        .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
        .filter(|u| homepage_url.as_deref() != Some(*u))
        .map(str::to_string);

    let mut bar_actions: Vec<AnyElement> = Vec::new();
    if let Some(url) = homepage_url {
        let tip = url.clone();
        let b_link = bridge.clone();
        bar_actions.push(
            view()
                .tooltip(tonal_tooltip(tip, theme))
                .child(secondary_btn(
                    locale.tr("Website", "主页", "主頁"),
                    Some(icons::external_link()),
                    false,
                    false,
                    28.0,
                    theme,
                    move || b_link.send(ManagementCommand::OpenExternalUrl { url: url.clone() }),
                ))
                .into_element(),
        );
    }
    if let Some(url) = repo_url {
        let tip = url.clone();
        let b_link = bridge.clone();
        bar_actions.push(
            view()
                .tooltip(tonal_tooltip(tip, theme))
                .child(secondary_btn(
                    locale.tr("Repository", "源码仓库", "原始碼倉庫"),
                    Some(icons::external_link()),
                    false,
                    false,
                    28.0,
                    theme,
                    move || b_link.send(ManagementCommand::OpenExternalUrl { url: url.clone() }),
                ))
                .into_element(),
        );
    }
    let on_bar_install = trigger_install.clone();
    bar_actions.push(accent_cta_btn(
        install_label,
        None,
        busy,
        28.0,
        theme,
        move || on_bar_install(),
    ));

    let b_back = bridge.clone();
    let title_badge = mcp_lifecycle_badge(target.status.as_deref(), locale, theme)
        .map(|(label, tone)| status_badge(label, tone).into_element());
    let bar = workbench_breadcrumb_bar(
        locale.tr("MCP Servers", "MCP 服务器", "MCP 伺服器"),
        target.name.clone(),
        title_badge,
        bar_actions,
        DETAIL_STAGE_MAX_WIDTH,
        STAGE_HORIZONTAL_PADDING,
        theme,
        move || b_back.send(ManagementCommand::CancelMcpMarketInstall),
    );

    let agents_for_fact = snap.agents.clone();
    let agents_fact_value = dynamic(move || {
        let selected: Vec<String> = local.install_agents.get().into_iter().collect();
        facts_agents_summary(&selected, &agents_for_fact, locale, theme)
    });

    let runtime_fact = i18n::mcp_runtime_mode_label(target.transport, locale);
    let config_fact = format_mcp_market_env_summary(&target.env, locale);
    let package_fact = target
        .package_kind
        .as_deref()
        .and_then(|kind| i18n::mcp_package_kind_label(kind, locale))
        .or_else(|| {
            (target.transport == McpServerTransportKind::Stdio)
                .then(|| {
                    target
                        .command
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                })
                .flatten()
        });

    let publisher_fact = target
        .author
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&target.id)
        .to_string();

    let mut specs = vec![
        DetailSpecItem::custom(
            locale.tr("Agents", "启用 Agent", "啟用 Agent"),
            agents_fact_value,
        ),
        DetailSpecItem::text(
            locale.tr("Runtime", "运行方式", "執行方式"),
            runtime_fact,
            false,
            theme,
        ),
        DetailSpecItem::text(
            locale.tr("Config", "配置要求", "設定需求"),
            config_fact,
            false,
            theme,
        ),
    ];

    if let Some(package) = package_fact {
        specs.push(DetailSpecItem::text(
            locale.tr("Distribution", "分发方式", "發佈方式"),
            package,
            false,
            theme,
        ));
    }

    specs.push(DetailSpecItem::text(
        locale.tr("Publisher", "发布者", "發布者"),
        publisher_fact,
        false,
        theme,
    ));

    if let Some(version) = target
        .version
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        specs.push(DetailSpecItem::text(
            locale.tr("Version", "版本", "版本"),
            format!("v{}", version.trim_start_matches('v')),
            true,
            theme,
        ));
    }

    if let Some(updated) = target.updated_at.as_deref().and_then(market_timestamp_date) {
        specs.push(DetailSpecItem::text(
            locale.tr("Updated", "更新日期", "更新日期"),
            updated,
            false,
            theme,
        ));
    }

    let card_title_badge = installed.then(|| {
        status_badge(locale.tr("Installed", "已安装", "已安裝"), theme.success).into_element()
    });
    let meta_line = if !target.id.trim().is_empty() && target.id.trim() != target.name.trim() {
        format!("MCP · {}", target.id.trim())
    } else {
        format!("MCP · {}", i18n::mcp_transport_label(target.transport))
    };

    let identity_plate = detail_identity_plate(
        resource_mark_slot(icon_uri, icons::plug(), 48.0, theme).into_element(),
        target.name.clone(),
        card_title_badge,
        Some(meta_line),
        target.description.clone(),
        specs,
        theme,
    );

    let error_slot = dynamic(move || {
        if let Some(err) = local.install_error.get() {
            callout_banner(icons::alert_triangle(), err, theme.danger, None, theme)
        } else {
            view().size(px(0.0)).into_element()
        }
    });

    let mut stage = view()
        .w_full()
        .pt(px(20.0))
        .pb(px(56.0))
        .flex_col()
        .gap(px(18.0))
        .child(identity_plate)
        .child(error_slot);

    let cmd_preview = mcp_market_command_preview(&target);
    let mut config_children: Vec<AnyElement> = Vec::new();
    if !cmd_preview.is_empty() {
        let transport_title = match target.transport {
            McpServerTransportKind::Stdio => locale.tr(
                "Local stdio command",
                "本地 stdio 启动命令",
                "本機 stdio 啟動指令",
            ),
            McpServerTransportKind::Http => locale.tr(
                "Streamable HTTP endpoint",
                "远程 HTTP 服务端点",
                "遠端 HTTP 服務端點",
            ),
            McpServerTransportKind::Sse => locale.tr(
                "Server-Sent Events endpoint",
                "远程 SSE 服务端点",
                "遠端 SSE 服務端點",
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
                            .w_full()
                            .min_w(px(0.0))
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
        stage = stage.child(section_card(
            Some(locale.tr("Connection & parameters", "连接与参数", "連線與參數")),
            Some(if target.transport == McpServerTransportKind::Stdio {
                locale.tr(
                    "Credentials stay on this device; the command launches locally when enabled agents connect.",
                    "凭据仅保存在本机，启用后由对应 Agent 按需拉起本地进程。",
                    "憑證僅儲存在本機，啟用後由對應 Agent 依需求拉起本機處理程序。",
                )
            } else {
                locale.tr(
                    "Connects remotely over HTTP/SSE without spawning a local subprocess.",
                    "通过远程 HTTP/SSE 协议连接，无需在本机运行子进程。",
                    "透過遠端 HTTP/SSE 協定連線，無需在本機執行子處理程序。",
                )
            }),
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
    stage = stage.child(matrix_slot);

    if !target.env.is_empty() {
        let b_cancel = bridge;
        let on_bottom_install = trigger_install;
        stage = stage.child(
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

    view()
        .size_full()
        .flex_col()
        .min_h(px(0.0))
        .w_full()
        .child(bar)
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .child(centered_stage(
                    DETAIL_STAGE_MAX_WIDTH,
                    STAGE_HORIZONTAL_PADDING,
                    stage,
                )),
        )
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_market_search_banner_covers_translated_and_short_queries() {
        let translated_zh = mcp_market_search_banner_text(
            Some(McpMarketSearchNotice::TranslatedKeywords),
            &["feishu".to_string(), "lark".to_string()],
            NshLocale::ZhCn,
        )
        .expect("translated banner should show in zh-CN");
        assert!(translated_zh.contains("feishu, lark"));
        assert!(translated_zh.contains("英文服务名"));

        let short_en = mcp_market_search_banner_text(
            Some(McpMarketSearchNotice::QueryTooShort),
            &[],
            NshLocale::En,
        )
        .expect("short-query banner should show in en");
        assert!(short_en.contains("3 characters"));

        assert_eq!(
            mcp_market_search_banner_text(
                Some(McpMarketSearchNotice::NonAsciiUnsupported),
                &[],
                NshLocale::ZhCn,
            ),
            None
        );
        assert_eq!(
            mcp_market_search_banner_text(None, &[], NshLocale::En),
            None
        );
    }

    #[test]
    fn mcp_market_empty_detail_explains_non_ascii_and_translated_misses() {
        let mut mcp = McpSlice {
            market_search_notice: Some(McpMarketSearchNotice::NonAsciiUnsupported),
            ..McpSlice::default()
        };
        let non_ascii = mcp_market_empty_detail_text(&mcp, NshLocale::ZhCn);
        assert!(non_ascii.contains("英文关键词"));

        mcp.market_search_notice = Some(McpMarketSearchNotice::TranslatedKeywords);
        mcp.market_effective_queries = vec!["feiniu".to_string()];
        let translated_miss = mcp_market_empty_detail_text(&mcp, NshLocale::ZhCn);
        assert!(translated_miss.contains("feiniu"));

        mcp.market_error = Some("network offline".to_string());
        assert_eq!(
            mcp_market_empty_detail_text(&mcp, NshLocale::ZhCn),
            "network offline"
        );
    }
}
