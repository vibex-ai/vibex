//! MCP management workspace: Master sidebar, Sticky Identity detail workbench,
//! inline editor, native import, and official MCP market.

pub mod editor;
pub mod market;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use nsh_core::prelude::*;
use vibex_core::{
    McpServer, McpServerScopeKind, McpServerStatus, McpServerTransportKind, ResourceDiscoveryStatus,
};
use vibex_nsh_ui::{
    NshTheme, danger_btn, empty_state, ghost_btn, icons, kv_row, muted_pill, primary_btn,
    search_bar, secondary_btn, section_card, status_pill, tonal_tooltip,
};

use crate::{
    bridge::{
        ManagementBridge, ManagementCommand, ManagementSnapshot, mcp_market_entry_id,
        mcp_server_endpoint_summary, resource_market_icon_url,
    },
    i18n,
    overlays::ConfirmModalState,
    shared::{
        ImportCandidateRow, MatrixAgentRow, agent_enablement_matrix_card, market_entry_button,
        native_import_view, resource_mark_slot, resource_sidebar_row, resource_sidebar_skeleton,
        validation_result_banner,
    },
};

/// Local NSH Signals owned by the MCP workspace so text editing and search
/// never round-trip across the GPUI bridge on every keystroke.
#[derive(Clone, Copy)]
pub struct McpLocalState {
    pub sidebar_search: Signal<String>,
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
    // Market search & install review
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
            sidebar_search: signal(String::new()),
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

/// Filter installed MCP servers by case-insensitive sidebar query.
pub fn filter_mcp_servers<'a>(servers: &'a [McpServer], query: &str) -> Vec<&'a McpServer> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return servers.iter().collect();
    }
    servers
        .iter()
        .filter(|s| {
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

/// Master sidebar for the MCP section.
pub fn render_mcp_sidebar(
    snap: ManagementSnapshot,
    local: McpLocalState,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let b_new = bridge.clone();
    let b_import = bridge.clone();
    let b_market = bridge.clone();

    let header = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            text(locale.tr("MCP management", "MCP 管理", "MCP 管理"))
                .text_size(px(14.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg)
                .truncate(),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .flex_shrink_0()
                .child(
                    view()
                        .tooltip(tonal_tooltip(
                            locale.tr("Import existing MCP", "导入现有 MCP", "匯入現有 MCP"),
                            theme,
                        ))
                        .child(ghost_btn(
                            locale.tr("Import", "导入", "匯入"),
                            None,
                            false,
                            false,
                            28.0,
                            theme,
                            move || b_import.send(ManagementCommand::OpenMcpImport),
                        )),
                )
                .child(primary_btn(
                    locale.tr("New", "新建", "新增"),
                    None,
                    false,
                    28.0,
                    theme,
                    move || b_new.send(ManagementCommand::OpenMcpEditor { server_id: None }),
                )),
        );

    let market_btn = market_entry_button(
        locale.tr("Browse MCP market", "浏览 MCP 市场", "瀏覽 MCP 市集"),
        snap.mcp.market_open,
        theme,
        move || b_market.send(ManagementCommand::OpenMcpMarket),
    );

    let search = search_bar(
        local.sidebar_search,
        locale.tr("Search MCP servers", "搜索 MCP 服务器", "搜尋 MCP 伺服器"),
        false,
        32.0,
        theme,
        move |val| local.sidebar_search.set(val),
    );

    let list = dynamic(move || {
        let query = local.sidebar_search.get();
        let mcp = &snap.mcp;
        if mcp.loading && mcp.servers.is_empty() {
            return resource_sidebar_skeleton(5, theme);
        }
        let filtered = filter_mcp_servers(&mcp.servers, &query);
        if filtered.is_empty() {
            let desc = if query.trim().is_empty() {
                locale.tr(
                    "Create a server, import from a local agent, or browse the MCP market.",
                    "可新建服务器、从本地 Agent 导入或浏览 MCP 市场安装。",
                    "可新增伺服器、從本地 Agent 匯入或瀏覽 MCP 市集安裝。",
                )
            } else {
                locale.tr(
                    "No MCP servers match the current filter.",
                    "没有匹配当前搜索词的 MCP 服务器。",
                    "沒有符合目前搜尋詞的 MCP 伺服器。",
                )
            };
            return empty_state(
                icons::plug(),
                locale.tr("No MCP servers", "暂无 MCP 服务器", "暫無 MCP 伺服器"),
                Some(desc.to_string()),
                None,
                theme,
            );
        }

        let mut col = view().w_full().flex_col().gap(px(6.0));
        for server in filtered {
            let id = server.id.as_str().to_string();
            let is_selected = !mcp.market_open
                && !mcp.import_open
                && !mcp.editor_open
                && mcp.selected_id.as_deref() == Some(id.as_str());
            let enabled_agents: Vec<String> = server
                .agent_matrix
                .iter()
                .filter(|m| m.enabled)
                .map(|m| m.agent_id.as_str().to_string())
                .collect();
            let subtitle = format!(
                "{} · {}",
                i18n::mcp_transport_label(server.transport_kind),
                i18n::mcp_scope_label(server.scope_kind, locale),
            );
            let icon_uri = mcp_market_entry_id(&server.tags)
                .and_then(|id| snap.market_icons.get(id))
                .or_else(|| {
                    resource_market_icon_url(&server.tags)
                        .and_then(|url| snap.market_icons.get(url))
                })
                .map(String::as_str);
            let b_sel = bridge.clone();
            let id_click = id.clone();

            col = col.child(resource_sidebar_row(
                server.display_name.clone(),
                subtitle,
                icon_uri,
                icons::plug(),
                server.status == McpServerStatus::Enabled,
                is_selected,
                &enabled_agents,
                &snap.agents,
                theme,
                move || {
                    b_sel.send(ManagementCommand::SelectMcpServer {
                        id: id_click.clone(),
                    })
                },
            ));
        }
        col.into_element()
    });

    view()
        .size_full()
        .flex_col()
        .min_h(px(0.0))
        .bg(theme.surface_card)
        .p(px(14.0))
        .gap(px(10.0))
        .child(header)
        .child(market_btn)
        .child(search)
        .child(scroll().flex_1().min_h(px(0.0)).w_full().child(list))
        .into_element()
}

/// Detail workbench for the MCP section (Editor / Import / Market / Server Detail).
pub fn render_mcp_detail(
    snap: ManagementSnapshot,
    local: McpLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    if snap.mcp.editor_open {
        return editor::render_mcp_editor(&snap, local, theme, bridge);
    }
    if snap.mcp.import_open {
        return render_mcp_import(&snap, theme, bridge);
    }
    if snap.mcp.market_open {
        return market::render_mcp_market(snap, local, theme, bridge);
    }
    render_mcp_server_detail(&snap, confirm_modal, theme, bridge)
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

    let b_detect = bridge.clone();
    let b_import = bridge;

    native_import_view(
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
        move || b_detect.send(ManagementCommand::DiscoverMcpServers),
        move |discovery_id| b_import.send(ManagementCommand::ImportMcpDiscovery { discovery_id }),
    )
}

fn render_mcp_server_detail(
    snap: &ManagementSnapshot,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let selected = snap
        .mcp
        .selected_id
        .as_deref()
        .and_then(|id| snap.mcp.servers.iter().find(|s| s.id.as_str() == id));

    let Some(server) = selected else {
        let b_new = bridge.clone();
        let b_mkt = bridge;
        let cta = view()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(primary_btn(
                locale.tr("Browse MCP market", "浏览 MCP 市场", "瀏覽 MCP 市集"),
                None,
                false,
                30.0,
                theme,
                move || b_mkt.send(ManagementCommand::OpenMcpMarket),
            ))
            .child(secondary_btn(
                locale.tr("New MCP server", "新建 MCP 服务器", "新增 MCP 伺服器"),
                None,
                false,
                false,
                30.0,
                theme,
                move || b_new.send(ManagementCommand::OpenMcpEditor { server_id: None }),
            ))
            .into_element();

        return view()
            .size_full()
            .flex_col()
            .items_center()
            .justify_center()
            .p(px(28.0))
            .child(empty_state(
                icons::plug(),
                locale.tr(
                    "Select an MCP server",
                    "选择一个 MCP 服务器",
                    "選擇一個 MCP 伺服器",
                ),
                Some(
                    locale
                        .tr(
                            "Inspect server configuration, validate connectivity, or control which agents can use it.",
                            "在此查看服务器配置、验证连通性，并按 Agent 精细控制启用范围。",
                            "在此檢視伺服器設定、驗證連線能力，並按 Agent 精細控制啟用範圍。",
                        )
                        .to_string(),
                ),
                Some(cta),
                theme,
            ))
            .into_element();
    };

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

    let sticky_header = view()
        .w_full()
        .flex_shrink_0()
        .px(px(24.0))
        .pt(px(18.0))
        .pb(px(14.0))
        .bg(theme.canvas_bg)
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(14.0))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_row()
                .items_center()
                .gap(px(12.0))
                .child(resource_mark_slot(icon_uri, icons::plug(), 42.0, theme))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .flex_wrap()
                                .gap(px(6.0))
                                .child(
                                    text(server.display_name.clone())
                                        .text_size(px(17.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.fg)
                                        .truncate(),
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
                            .text_size(px(12.0))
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
                )),
        );

    let mut content = view()
        .w_full()
        .px(px(24.0))
        .pb(px(24.0))
        .flex_col()
        .gap(px(14.0));

    if let Some((val_id, msg, failed)) = &snap.mcp.validation
        && val_id == &server_id
    {
        content = content.child(validation_result_banner(msg, *failed, locale, theme));
    }

    // Configuration summary card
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

    // Agent enablement matrix card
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
        .child(sticky_header)
        .child(scroll().flex_1().min_h(px(0.0)).w_full().child(content))
        .into_element()
}
