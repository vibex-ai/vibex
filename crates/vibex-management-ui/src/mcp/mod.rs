//! MCP centered single-canvas workbench: Installed 1–3 column engineering grid,
//! embedded catalog view, centered detail sub-view with breadcrumb navigation,
//! inline editor, native import, and install review.

pub mod editor;
pub mod market;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use nsh_base::button;
use nsh_core::prelude::*;
use vibex_core::{
    McpMarketTransportFilter, McpServer, McpServerScopeKind, McpServerStatus,
    McpServerTransportKind, ResourceDiscoveryStatus,
};
use vibex_nsh_ui::{
    FilterChipItem, NshLocale, NshTheme, UnderlineTabItem, breadcrumb_header, card_grid,
    card_grid_columns, centered_stage, clamp_card_summary, danger_btn, empty_state,
    filter_chip_bar, icons, kv_row, muted_pill, primary_btn, search_bar, secondary_btn,
    section_card, skeleton_bar, status_pill, text_field_interactive, tonal_tooltip, workbench_card,
    workbench_underline_tabs,
};

use crate::{
    bridge::{
        ManagementBridge, ManagementCommand, ManagementSnapshot, mcp_market_entry_id,
        mcp_server_endpoint_summary, resource_market_icon_url,
    },
    i18n,
    overlays::ConfirmModalState,
    shared::{
        DETAIL_STAGE_MAX_WIDTH, ImportCandidateRow, MatrixAgentRow, STAGE_HORIZONTAL_PADDING,
        WORKBENCH_STAGE_MAX_WIDTH, agent_enablement_matrix_card, agent_logo_cluster,
        native_import_view, resource_mark_slot, validation_result_banner,
    },
};

/// Local NSH Signals owned by the MCP workbench so text editing, filtering,
/// and drill-down detail state never round-trip across the GPUI bridge on every keystroke.
#[derive(Clone, Copy)]
pub struct McpLocalState {
    pub installed_search: Signal<String>,
    pub installed_transport: Signal<Option<McpMarketTransportFilter>>,
    pub detail_id: Signal<Option<String>>,
    // Editor draft
    pub editor_nonce: Signal<u64>,
    pub draft_editing_id: Signal<Option<String>>,
    pub draft_transport: Signal<McpServerTransportKind>,
    pub draft_scope: Signal<McpServerScopeKind>,
    pub draft_name: Signal<String>,
    pub draft_command: Signal<String>,
    pub draft_args: Signal<String>,
    pub draft_url: Signal<String>,
    pub draft_env: Signal<String>,
    pub draft_headers: Signal<String>,
    pub draft_description: Signal<String>,
    pub draft_error: Signal<Option<String>>,
    // Catalog search & install review
    pub market_query_nonce: Signal<u64>,
    pub market_query: Signal<String>,
    pub install_nonce: Signal<u64>,
    pub install_env: Signal<BTreeMap<String, String>>,
    pub install_agents: Signal<BTreeSet<String>>,
    pub install_error: Signal<Option<String>>,
}

impl McpLocalState {
    pub fn init() -> Self {
        Self {
            installed_search: signal(String::new()),
            installed_transport: signal(None),
            detail_id: signal(None),
            editor_nonce: signal(0),
            draft_editing_id: signal(None),
            draft_transport: signal(McpServerTransportKind::Stdio),
            draft_scope: signal(McpServerScopeKind::User),
            draft_name: signal(String::new()),
            draft_command: signal(String::new()),
            draft_args: signal(String::new()),
            draft_url: signal(String::new()),
            draft_env: signal(String::new()),
            draft_headers: signal(String::new()),
            draft_description: signal(String::new()),
            draft_error: signal(None),
            market_query_nonce: signal(0),
            market_query: signal(String::new()),
            install_nonce: signal(0),
            install_env: signal(BTreeMap::new()),
            install_agents: signal(BTreeSet::new()),
            install_error: signal(None),
        }
    }

    /// Re-seed local Signals only when the host advances a session nonce.
    pub fn sync_from_snapshot(&self, snap: &ManagementSnapshot) {
        let mcp = &snap.mcp;
        if self.editor_nonce.get_untracked() != mcp.editor_nonce {
            self.editor_nonce.set(mcp.editor_nonce);
            self.draft_editing_id
                .set(mcp.editor_init.editing_id.clone());
            self.draft_transport.set(mcp.editor_init.transport);
            self.draft_scope.set(mcp.editor_init.scope);
            self.draft_name.set(mcp.editor_init.name.clone());
            self.draft_command.set(mcp.editor_init.command.clone());
            self.draft_args.set(mcp.editor_init.args_text.clone());
            self.draft_url.set(mcp.editor_init.url.clone());
            self.draft_env.set(mcp.editor_init.env_text.clone());
            self.draft_headers.set(mcp.editor_init.headers_text.clone());
            self.draft_description
                .set(mcp.editor_init.description.clone());
            self.draft_error.set(None);
        }

        if self.market_query_nonce.get_untracked() != mcp.market_query_nonce {
            self.market_query_nonce.set(mcp.market_query_nonce);
            self.market_query.set(mcp.market_query_seed.clone());
        }

        if self.install_nonce.get_untracked() != mcp.market_install_nonce {
            self.install_nonce.set(mcp.market_install_nonce);
            let mut defaults = BTreeMap::new();
            if let Some(target) = &mcp.market_install_target {
                for req in &target.env {
                    defaults.insert(
                        req.name.clone(),
                        req.default_value.clone().unwrap_or_default(),
                    );
                }
            }
            self.install_env.set(defaults);
            self.install_agents.set(mcp.market_install_agents.clone());
            self.install_error.set(None);
        }
    }
}

/// Filter installed MCP servers by case-insensitive query.
pub fn filter_mcp_servers<'a>(servers: &'a [McpServer], query: &str) -> Vec<&'a McpServer> {
    filter_mcp_servers_with_transport(servers, query, None)
}

/// Filter installed MCP servers by query and optional transport filter.
pub fn filter_mcp_servers_with_transport<'a>(
    servers: &'a [McpServer],
    query: &str,
    transport: Option<McpMarketTransportFilter>,
) -> Vec<&'a McpServer> {
    let q = query.trim().to_lowercase();
    servers
        .iter()
        .filter(|s| match transport {
            None => true,
            Some(McpMarketTransportFilter::Local) => {
                s.transport_kind == McpServerTransportKind::Stdio
            }
            Some(McpMarketTransportFilter::Remote) => matches!(
                s.transport_kind,
                McpServerTransportKind::Http | McpServerTransportKind::Sse
            ),
        })
        .filter(|s| {
            if q.is_empty() {
                return true;
            }
            s.display_name.to_lowercase().contains(&q)
                || s.id.as_str().to_lowercase().contains(&q)
                || i18n::mcp_transport_label(s.transport_kind)
                    .to_lowercase()
                    .contains(&q)
                || format!("{:?}", s.scope_kind).to_lowercase().contains(&q)
                || s.tags.iter().any(|t| t.to_lowercase().contains(&q))
                || s.command
                    .as_deref()
                    .is_some_and(|c| c.to_lowercase().contains(&q))
                || s.url
                    .as_deref()
                    .is_some_and(|u| u.to_lowercase().contains(&q))
                || s.description
                    .as_deref()
                    .is_some_and(|d| d.to_lowercase().contains(&q))
        })
        .collect()
}

/// Top-level single-canvas MCP workbench router.
pub fn render_mcp_workbench(
    snap: ManagementSnapshot,
    local: McpLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    workbench_width: f32,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    if snap.mcp.editor_open {
        return editor::render_mcp_editor(&snap, local, theme, bridge);
    }
    if snap.mcp.import_open {
        return render_mcp_import(&snap, theme, bridge);
    }
    if snap.mcp.market_open
        && let Some(target) = snap.mcp.market_install_target.clone()
    {
        return market::render_mcp_install_review(&snap, target, local, theme, bridge);
    }

    dynamic(move || {
        if !snap.mcp.market_open
            && let Some(detail_id) = local.detail_id.get()
            && let Some(server) = snap
                .mcp
                .servers
                .iter()
                .find(|s| s.id.as_str() == detail_id.as_str())
        {
            return render_mcp_server_detail(
                &snap,
                server,
                local,
                confirm_modal,
                theme,
                bridge.clone(),
            );
        }
        render_mcp_canvas(&snap, local, workbench_width, theme, bridge.clone())
    })
    .into_element()
}

fn render_mcp_canvas(
    snap: &ManagementSnapshot,
    local: McpLocalState,
    workbench_width: f32,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let in_catalog = snap.mcp.market_open;
    let grid_inner_width =
        (workbench_width.min(WORKBENCH_STAGE_MAX_WIDTH) - STAGE_HORIZONTAL_PADDING * 2.0).max(0.0);
    let columns = card_grid_columns(grid_inner_width);

    let b_import = bridge.clone();
    let b_new = bridge.clone();

    let header_row = view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            view()
                .flex_1()
                .min_w(px(220.0))
                .flex_col()
                .gap(px(4.0))
                .child(
                    text(locale.tr("MCP Servers", "MCP 服务器", "MCP 伺服器"))
                        .text_size(px(19.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg),
                )
                .child(
                    text(locale.tr(
                        "Connect local stdio processes or remote HTTP/SSE endpoints and assign them per agent.",
                        "连接本地 stdio 与远程 HTTP/SSE 工具服务器，并按 Agent 精细分配启用范围。",
                        "連接本地 stdio 與遠端 HTTP/SSE 工具伺服器，並依 Agent 精細分配啟用範圍。",
                    ))
                    .text_size(px(12.5))
                    .text_color(theme.fg_muted),
                ),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .flex_shrink_0()
                .child(
                    view()
                        .tooltip(tonal_tooltip(
                            locale.tr("Import existing MCP", "导入现有 MCP", "匯入現有 MCP"),
                            theme,
                        ))
                        .child(secondary_btn(
                            locale.tr("Import", "导入", "匯入"),
                            None,
                            false,
                            false,
                            30.0,
                            theme,
                            move || b_import.send(ManagementCommand::OpenMcpImport),
                        )),
                )
                .child(primary_btn(
                    locale.tr("New", "新建", "新增"),
                    Some(icons::plus()),
                    false,
                    30.0,
                    theme,
                    move || b_new.send(ManagementCommand::OpenMcpEditor { server_id: None }),
                )),
        );

    let active_tab = usize::from(in_catalog);
    let b_tabs = bridge.clone();
    let tabs = workbench_underline_tabs(
        vec![
            UnderlineTabItem::new(locale.tr("Installed", "已安装", "已安裝"))
                .with_badge(snap.mcp.servers.len().to_string()),
            UnderlineTabItem::new(locale.tr("Browse Catalog", "浏览目录", "瀏覽目錄")),
        ],
        active_tab,
        theme,
        move |tab_idx| {
            local.detail_id.set(None);
            if tab_idx == 1 {
                b_tabs.send(ManagementCommand::OpenMcpMarket);
            } else {
                b_tabs.send(ManagementCommand::CloseMcpMarket);
            }
        },
    );

    let search_control: AnyElement = if in_catalog {
        let b_change = bridge.clone();
        let b_submit = bridge.clone();
        view()
            .w(px(256.0))
            .flex_shrink_0()
            .child(text_field_interactive(
                move || local.market_query.get(),
                locale.tr("Search catalog...", "搜索目录...", "搜尋目錄..."),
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
            ))
            .into_element()
    } else {
        view()
            .w(px(256.0))
            .flex_shrink_0()
            .child(search_bar(
                local.installed_search,
                locale.tr(
                    "Filter installed...",
                    "筛选已安装服务器...",
                    "篩選已安裝伺服器...",
                ),
                false,
                32.0,
                theme,
                move |val| local.installed_search.set(val),
            ))
            .into_element()
    };

    let transport_chips: AnyElement = if in_catalog {
        let active_transport = mcp_transport_chip_id(snap.mcp.market_transport);
        let b_filter = bridge.clone();
        filter_chip_bar(
            mcp_transport_chip_items(locale),
            active_transport,
            theme,
            move |id| {
                b_filter.send(ManagementCommand::SetMcpMarketTransport {
                    transport: parse_mcp_transport_chip(&id),
                });
            },
        )
    } else {
        dynamic(move || {
            let active_transport = mcp_transport_chip_id(local.installed_transport.get());
            filter_chip_bar(
                mcp_transport_chip_items(locale),
                active_transport,
                theme,
                move |id| local.installed_transport.set(parse_mcp_transport_chip(&id)),
            )
        })
        .into_element()
    };

    let tool_band = view()
        .w_full()
        .border_b_1()
        .border_b_color(theme.divider_border)
        .flex_row()
        .flex_wrap()
        .items_end()
        .justify_between()
        .gap(px(12.0))
        .child(tabs)
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .pb(px(8.0))
                .child(search_control)
                .child(transport_chips),
        );

    let main_body = if in_catalog {
        market::render_mcp_market_content(snap, columns, theme, bridge)
    } else {
        render_mcp_installed_grid(snap, local, columns, theme, bridge)
    };

    let stage_content = view()
        .w_full()
        .pt(px(22.0))
        .pb(px(32.0))
        .flex_col()
        .gap(px(18.0))
        .child(header_row)
        .child(tool_band)
        .child(main_body);

    scroll()
        .size_full()
        .min_h(px(0.0))
        .min_w(px(0.0))
        .child(centered_stage(
            WORKBENCH_STAGE_MAX_WIDTH,
            STAGE_HORIZONTAL_PADDING,
            stage_content,
        ))
        .into_element()
}

fn mcp_transport_chip_items(locale: NshLocale) -> Vec<FilterChipItem> {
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
    ]
}

fn mcp_transport_chip_id(filter: Option<McpMarketTransportFilter>) -> &'static str {
    match filter {
        None => "all",
        Some(McpMarketTransportFilter::Local) => "local",
        Some(McpMarketTransportFilter::Remote) => "remote",
    }
}

fn parse_mcp_transport_chip(id: &str) -> Option<McpMarketTransportFilter> {
    match id {
        "local" => Some(McpMarketTransportFilter::Local),
        "remote" => Some(McpMarketTransportFilter::Remote),
        _ => None,
    }
}

fn render_mcp_installed_grid(
    snap: &ManagementSnapshot,
    local: McpLocalState,
    columns: usize,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let snap = snap.clone();

    dynamic(move || {
        let query = local.installed_search.get();
        let transport = local.installed_transport.get();
        let mcp = &snap.mcp;

        if mcp.loading && mcp.servers.is_empty() {
            let mut skeletons = Vec::with_capacity(3);
            for _ in 0..3 {
                skeletons.push(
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
                                        .child(skeleton_bar(Some(90.0), 10.0, theme)),
                                ),
                        )
                        .child(skeleton_bar(None, 11.0, theme))
                        .into_element(),
                );
            }
            return card_grid(skeletons, columns, 14.0).into_element();
        }

        let filtered = filter_mcp_servers_with_transport(&mcp.servers, &query, transport);
        if filtered.is_empty() {
            if mcp.servers.is_empty() {
                let b_catalog = bridge.clone();
                let b_new = bridge.clone();
                let cta = view()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(primary_btn(
                        locale.tr("Browse Catalog", "浏览目录", "瀏覽目錄"),
                        None,
                        false,
                        30.0,
                        theme,
                        move || b_catalog.send(ManagementCommand::OpenMcpMarket),
                    ))
                    .child(secondary_btn(
                        locale.tr("New MCP server", "新建 MCP 服务器", "新增 MCP 伺服器"),
                        Some(icons::plus()),
                        false,
                        false,
                        30.0,
                        theme,
                        move || b_new.send(ManagementCommand::OpenMcpEditor { server_id: None }),
                    ))
                    .into_element();

                return empty_state(
                    icons::plug(),
                    locale.tr("No MCP servers installed", "尚未安装 MCP 服务器", "尚未安裝 MCP 伺服器"),
                    Some(
                        locale
                            .tr(
                                "Install from the registry catalog, import from local agents, or add a custom stdio / HTTP server.",
                                "可从目录一键安装、导入本地 Agent 已有配置，或手动新建自定义 MCP 服务器。",
                                "可從目錄一鍵安裝、匯入本地 Agent 已有設定，或手動新增自訂 MCP 伺服器。",
                            )
                            .to_string(),
                    ),
                    Some(cta),
                    theme,
                );
            }

            let clear_cta = secondary_btn(
                locale.tr("Clear filters", "清除筛选", "清除篩選"),
                None,
                false,
                false,
                30.0,
                theme,
                move || {
                    local.installed_search.set(String::new());
                    local.installed_transport.set(None);
                },
            );
            return empty_state(
                icons::plug(),
                locale.tr(
                    "No matching MCP servers",
                    "未找到匹配的 MCP 服务器",
                    "未找到符合的 MCP 伺服器",
                ),
                Some(
                    locale
                        .tr(
                            "Try clearing the search query or switching the transport filter.",
                            "请尝试清空搜索词或切换传输方式筛选。",
                            "請嘗試清空搜尋詞或切換傳輸方式篩選。",
                        )
                        .to_string(),
                ),
                Some(clear_cta),
                theme,
            );
        }

        let mut cards = Vec::with_capacity(filtered.len());
        for server in filtered {
            cards.push(render_mcp_installed_card(
                &snap,
                server,
                local,
                theme,
                bridge.clone(),
            ));
        }
        card_grid(cards, columns, 14.0).into_element()
    })
    .into_element()
}

fn render_mcp_installed_card(
    snap: &ManagementSnapshot,
    server: &McpServer,
    local: McpLocalState,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let id = server.id.as_str().to_string();
    let enabled_agents: Vec<String> = server
        .agent_matrix
        .iter()
        .filter(|m| m.enabled)
        .map(|m| m.agent_id.as_str().to_string())
        .collect();

    let icon_uri = mcp_market_entry_id(&server.tags)
        .and_then(|entry_id| snap.market_icons.get(entry_id))
        .or_else(|| {
            resource_market_icon_url(&server.tags).and_then(|url| snap.market_icons.get(url))
        })
        .map(String::as_str);

    let status_tone = match server.status {
        McpServerStatus::Enabled => theme.success,
        McpServerStatus::Disabled => theme.fg_muted,
    };

    let endpoint_summary = mcp_server_endpoint_summary(server);
    let (desc_text, desc_color) = match server
        .description
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(d) => (clamp_card_summary(d, 84), theme.fg_secondary),
        None if !endpoint_summary.is_empty() => {
            (clamp_card_summary(&endpoint_summary, 76), theme.fg_muted)
        }
        None => (
            locale
                .tr(
                    "Managed MCP server configuration",
                    "由 Vibex 统一管理的 MCP 服务器配置",
                    "由 Vibex 統一管理的 MCP 伺服器設定",
                )
                .to_string(),
            theme.fg_muted,
        ),
    };

    let footnote_left = format!(
        "{} · {}",
        i18n::mcp_transport_label(server.transport_kind),
        i18n::mcp_scope_label(server.scope_kind, locale),
    );
    let agent_cluster = if enabled_agents.is_empty() {
        text(locale.tr("0 agents", "未分配 Agent", "未分配 Agent"))
            .text_size(px(10.5))
            .text_color(theme.fg_muted)
            .into_element()
    } else {
        agent_logo_cluster(&enabled_agents, &snap.agents, theme)
    };

    let id_click = id;
    let card_inner = workbench_card(theme)
        .p(px(14.0))
        .justify_between()
        .gap(px(10.0))
        .child(
            view()
                .w_full()
                .flex_col()
                .gap(px(10.0))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex_row()
                                .items_center()
                                .gap(px(10.0))
                                .child(resource_mark_slot(icon_uri, icons::plug(), 36.0, theme))
                                .child(
                                    text(server.display_name.clone())
                                        .text_size(px(13.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.fg)
                                        .truncate(),
                                ),
                        )
                        .child(status_pill(
                            i18n::mcp_status_label(server.status, locale),
                            status_tone,
                            true,
                            theme,
                        )),
                )
                .child(
                    view().w_full().min_h(px(40.0)).pb(px(2.0)).child(
                        text(desc_text)
                            .text_size(px(12.0))
                            .line_height(px(19.0))
                            .text_color(desc_color),
                    ),
                ),
        )
        .child(
            view()
                .w_full()
                .pt(px(9.0))
                .border_t_1()
                .border_t_color(theme.divider_border)
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    text(footnote_left)
                        .text_size(px(11.0))
                        .font_family(SharedString::from("monospace"))
                        .text_color(theme.fg_muted)
                        .truncate(),
                )
                .child(view().flex_shrink_0().child(agent_cluster)),
        );

    button()
        .on_press(move || {
            local.detail_id.set(Some(id_click.clone()));
            bridge.send(ManagementCommand::SelectMcpServer {
                id: id_click.clone(),
            });
        })
        .w_full()
        .bg(rgba(0x00000000))
        .child(card_inner)
        .into_element()
}

fn render_mcp_import(
    snap: &ManagementSnapshot,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let discovering = snap.mcp.busy_action.as_deref() == Some("discover");
    let busy_import = snap
        .mcp
        .busy_action
        .as_deref()
        .is_some_and(|a| a == "import" || a.starts_with("import:"));
    let rows: Vec<ImportCandidateRow> = snap
        .mcp
        .discovery
        .as_ref()
        .map(|resp| {
            resp.discoveries
                .iter()
                .map(|d| {
                    let detail = d
                        .diagnostics
                        .first()
                        .map(|m| format!("{}: {}", m.key, m.value));
                    let display_name = d
                        .candidate
                        .as_ref()
                        .map(|c| c.display_name.clone())
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| d.import_key.clone());
                    ImportCandidateRow {
                        discovery_id: d.discovery_id.clone(),
                        display_name,
                        source_agent: d.source_agent_id.as_str().to_string(),
                        source_path: d.source_path.clone(),
                        status: d.status,
                        detail,
                        can_import: d.status == ResourceDiscoveryStatus::Importable
                            && d.candidate.is_some(),
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    let b_back = bridge.clone();
    let b_detect = bridge.clone();
    let b_import = bridge;

    native_import_view(
        locale.tr("MCP Servers", "MCP 服务器", "MCP 伺服器"),
        locale.tr("Import existing MCP", "导入现有 MCP", "匯入現有 MCP"),
        locale.tr(
            "Bring MCP servers already configured in local agents into Vibex.",
            "将本地其他 Agent 已配置的 MCP 服务器导入 Vibex 统一管理。",
            "將本地其他 Agent 已設定的 MCP 伺服器匯入 Vibex 統一管理。",
        ),
        discovering,
        busy_import,
        rows,
        locale,
        theme,
        move || b_back.send(ManagementCommand::CloseMcpImport),
        move || b_detect.send(ManagementCommand::DiscoverMcpServers),
        move |discovery_id| b_import.send(ManagementCommand::ImportMcpDiscovery { discovery_id }),
    )
}

fn render_mcp_server_detail(
    snap: &ManagementSnapshot,
    server: &McpServer,
    local: McpLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let server_id = server.id.as_str().to_string();
    let busy = snap.mcp.busy_action.is_some();
    let validating =
        snap.mcp.busy_action.as_deref() == Some(format!("validate:{server_id}").as_str());
    let status_tone = match server.status {
        McpServerStatus::Enabled => theme.success,
        McpServerStatus::Disabled => theme.fg_muted,
    };
    let icon_uri = mcp_market_entry_id(&server.tags)
        .and_then(|id| snap.market_icons.get(id))
        .or_else(|| {
            resource_market_icon_url(&server.tags).and_then(|url| snap.market_icons.get(url))
        })
        .map(String::as_str);

    let id_edit = server_id.clone();
    let b_edit = bridge.clone();
    let id_val = server_id.clone();
    let b_val = bridge.clone();
    let id_del = server_id.clone();
    let name_del = server.display_name.clone();

    let actions = view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .flex_shrink_0()
        .child(secondary_btn(
            locale.tr("Edit", "编辑", "編輯"),
            None,
            busy,
            false,
            30.0,
            theme,
            move || {
                b_edit.send(ManagementCommand::OpenMcpEditor {
                    server_id: Some(id_edit.clone()),
                })
            },
        ))
        .child(secondary_btn(
            if validating {
                locale.tr("Validating", "验证中", "驗證中")
            } else {
                locale.tr("Validate", "验证", "驗證")
            },
            None,
            busy,
            false,
            30.0,
            theme,
            move || b_val.send(ManagementCommand::ValidateMcpServer { id: id_val.clone() }),
        ))
        .child(danger_btn(
            locale.tr("Delete", "删除", "刪除"),
            None,
            false,
            busy,
            30.0,
            theme,
            move || {
                confirm_modal.set(Some(ConfirmModalState::DeleteMcp {
                    id: id_del.clone(),
                    name: name_del.clone(),
                }));
            },
        ))
        .into_element();

    let header = view()
        .w_full()
        .flex_shrink_0()
        .pt(px(20.0))
        .pb(px(12.0))
        .bg(theme.canvas_bg)
        .child(centered_stage(
            DETAIL_STAGE_MAX_WIDTH,
            STAGE_HORIZONTAL_PADDING,
            breadcrumb_header(
                vec![
                    format!("← {}", locale.tr("MCP Servers", "MCP 服务器", "MCP 伺服器")),
                    server.display_name.clone(),
                ],
                Some(actions),
                theme,
                move |idx| {
                    if idx == 0 {
                        local.detail_id.set(None);
                    }
                },
            ),
        ));

    let identity_card = view()
        .w_full()
        .p(px(16.0))
        .rounded(px(12.0))
        .bg(theme.card_surface)
        .border_1()
        .border_color(theme.card_border)
        .flex_row()
        .items_center()
        .gap(px(14.0))
        .child(resource_mark_slot(icon_uri, icons::plug(), 42.0, theme))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_col()
                .gap(px(5.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .flex_wrap()
                        .gap(px(6.0))
                        .child(
                            text(server.display_name.clone())
                                .text_size(px(16.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg),
                        )
                        .child(status_pill(
                            i18n::mcp_status_label(server.status, locale),
                            status_tone,
                            true,
                            theme,
                        ))
                        .child(muted_pill(
                            i18n::mcp_transport_label(server.transport_kind),
                            true,
                            theme,
                        ))
                        .child(muted_pill(
                            i18n::mcp_scope_label(server.scope_kind, locale),
                            false,
                            theme,
                        )),
                )
                .child(
                    text(
                        server
                            .description
                            .as_deref()
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or_else(|| {
                                locale.tr(
                                    "Managed MCP server configuration",
                                    "由 Vibex 统一管理的 MCP 服务器配置",
                                    "由 Vibex 統一管理的 MCP 伺服器設定",
                                )
                            })
                            .to_string(),
                    )
                    .text_size(px(12.5))
                    .line_height(px(18.5))
                    .text_color(theme.fg_secondary),
                ),
        );

    let mut content = view()
        .w_full()
        .pb(px(28.0))
        .flex_col()
        .gap(px(14.0))
        .child(identity_card);

    if let Some((val_id, msg, failed)) = &snap.mcp.validation
        && val_id == &server_id
    {
        content = content.child(validation_result_banner(msg, *failed, locale, theme));
    }

    let endpoint = mcp_server_endpoint_summary(server);
    let mut cfg_rows: Vec<AnyElement> = vec![
        kv_row(
            locale.tr("Transport", "传输方式", "傳輸方式"),
            i18n::mcp_transport_label(server.transport_kind),
            true,
            theme,
        ),
        kv_row(
            locale.tr("Scope", "作用域", "作用域"),
            i18n::mcp_scope_label(server.scope_kind, locale),
            false,
            theme,
        ),
    ];

    if !endpoint.is_empty() {
        cfg_rows.push(kv_row(
            if server.transport_kind == McpServerTransportKind::Stdio {
                locale.tr("Command", "启动命令", "啟動指令")
            } else {
                locale.tr("Endpoint URL", "服务端点", "服務端點")
            },
            endpoint,
            true,
            theme,
        ));
    }

    if !server.env.is_empty() {
        let keys = server
            .env
            .iter()
            .map(|e| e.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        cfg_rows.push(kv_row(
            locale.tr("Environment keys", "环境变量", "環境變數"),
            keys,
            true,
            theme,
        ));
    }

    if !server.headers.is_empty() {
        let keys = server
            .headers
            .iter()
            .map(|h| h.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        cfg_rows.push(kv_row(
            locale.tr("Headers", "请求头", "請求標頭"),
            keys,
            true,
            theme,
        ));
    }

    content = content.child(section_card(
        Some(locale.tr("Configuration", "连接配置", "連線設定")),
        None,
        None,
        cfg_rows,
        theme,
    ));

    let matrix_rows: Vec<MatrixAgentRow> = snap
        .agents
        .iter()
        .filter(|a| a.added)
        .map(|agent| {
            let entry = server
                .agent_matrix
                .iter()
                .find(|m| m.agent_id.as_str() == agent.id);
            MatrixAgentRow {
                agent_id: agent.id.clone(),
                display_name: agent.display_name.clone(),
                brand_identity: agent.brand_identity.clone(),
                enabled: entry.is_some_and(|e| e.enabled),
                source_kind: entry.map(|e| e.source_kind),
            }
        })
        .collect();

    let id_one = server_id.clone();
    let b_one = bridge.clone();
    let id_all = server_id;
    let b_all = bridge;

    content = content.child(agent_enablement_matrix_card(
        matrix_rows,
        busy,
        locale,
        theme,
        move |agent_id, enabled| {
            b_one.send(ManagementCommand::SetMcpAgentEnabled {
                id: id_one.clone(),
                agent_id,
                enabled,
            });
        },
        move |enabled| {
            b_all.send(ManagementCommand::SetMcpAllAgentsEnabled {
                id: id_all.clone(),
                enabled,
            });
        },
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
                    content,
                )),
        )
        .into_element()
}
