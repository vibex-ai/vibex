//! Unified full-canvas MCP workspace: compact header + single-row filter/search
//! dock, 3-column precision workbench cards for both catalog discovery and
//! installed servers, sticky breadcrumb detail views with framed identity
//! plates, inline editor, native import, and install review.

pub mod editor;
pub mod market;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use nsh_core::prelude::*;
use vibex_core::{
    McpMarketTransportFilter, McpServer, McpServerScopeKind, McpServerStatus,
    McpServerTransportKind, ResourceDiscoveryStatus,
};
use vibex_nsh_ui::{
    FilterChipItem, NshLocale, NshTheme, SegmentItem, accent_cta_btn, bind_card_grid_reveal_slot,
    card_grid, card_grid_columns, centered_stage, danger_btn, empty_state, icons, kv_row,
    pill_filter_bar, search_bar, search_bar_submit, secondary_btn, section_card, segmented_control,
    status_pill, tonal_tooltip, workbench_breadcrumb_bar,
};

use crate::{
    bridge::{
        ManagementBridge, ManagementCommand, ManagementSnapshot, McpEditorDraftInit,
        extract_url_host, format_epoch_ms_date, format_mcp_server_params_summary,
        mcp_draft_differs_from, mcp_market_entry_id, mcp_server_endpoint_summary,
        resource_market_icon_url, user_facing_tags,
    },
    i18n,
    overlays::ConfirmModalState,
    shared::{
        DETAIL_STAGE_MAX_WIDTH, DetailSpecItem, ImportCandidateRow, MatrixAgentRow,
        STAGE_HORIZONTAL_PADDING, WORKBENCH_STAGE_MAX_WIDTH, agent_enablement_matrix_card,
        agent_logo_cluster, card_footer_meta_text, catalog_card_frame, catalog_card_skeleton,
        detail_identity_plate, facts_agents_summary, native_import_view, resource_mark_slot,
        reveal_block, toolbar_divider, workbench_section_header, workbench_toolbar_dock,
    },
};

/// Coarse route mode for the MCP workspace so overview search bars stay stably
/// mounted while catalog search snapshots stream in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum McpRouteMode {
    Catalog,
    Installed,
    Editor,
    Import,
    InstallReview,
}

/// Local NSH Signals owned by the MCP workspace so text editing, filtering,
/// and drill-down detail state never round-trip across the bridge on every
/// keystroke.
#[derive(Clone, Copy)]
pub struct McpLocalState {
    pub route_mode: Signal<McpRouteMode>,
    pub installed_search: Signal<String>,
    pub installed_transport: Signal<Option<McpMarketTransportFilter>>,
    pub detail_id: Signal<Option<String>>,
    // Editor draft
    pub editor_nonce: Signal<u64>,
    pub draft_baseline: Signal<McpEditorDraftInit>,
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
    pub dirty: Signal<bool>,
    /// Authoritative host dirty flag mirrored from `McpSlice::dirty`.
    pub host_dirty: Signal<bool>,
    /// Last processed `McpSlice::pending_discard_nonce`.
    pub pending_discard_nonce: Signal<u64>,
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
            route_mode: signal(McpRouteMode::Catalog),
            installed_search: signal(String::new()),
            installed_transport: signal(None),
            detail_id: signal(None),
            editor_nonce: signal(0),
            draft_baseline: signal(McpEditorDraftInit::default()),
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
            dirty: signal(false),
            host_dirty: signal(false),
            pending_discard_nonce: signal(0),
            market_query_nonce: signal(0),
            market_query: signal(String::new()),
            install_nonce: signal(0),
            install_env: signal(BTreeMap::new()),
            install_agents: signal(BTreeSet::new()),
            install_error: signal(None),
        }
    }

    pub fn is_dirty(&self) -> bool {
        self.route_mode.get() == McpRouteMode::Editor && (self.dirty.get() || self.host_dirty.get())
    }

    pub fn is_dirty_untracked(&self) -> bool {
        self.route_mode.get_untracked() == McpRouteMode::Editor
            && (self.dirty.get_untracked() || self.host_dirty.get_untracked())
    }

    pub fn current_draft(&self) -> McpEditorDraftInit {
        McpEditorDraftInit {
            editing_id: self.draft_editing_id.get_untracked(),
            transport: self.draft_transport.get_untracked(),
            scope: self.draft_scope.get_untracked(),
            name: self.draft_name.get_untracked(),
            command: self.draft_command.get_untracked(),
            args_text: self.draft_args.get_untracked(),
            url: self.draft_url.get_untracked(),
            env_text: self.draft_env.get_untracked(),
            headers_text: self.draft_headers.get_untracked(),
            description: self.draft_description.get_untracked(),
        }
    }

    pub fn sync_dirty(&self, bridge: &Arc<ManagementBridge>) {
        let baseline = self.draft_baseline.get_untracked();
        let current = self.current_draft();
        let next = mcp_draft_differs_from(&baseline, &current);
        if self.dirty.get_untracked() != next || self.host_dirty.get_untracked() != next {
            self.dirty.set(next);
            self.host_dirty.set(next);
            bridge.send(ManagementCommand::SetMcpDirty { dirty: next });
        }
    }

    pub fn discard_draft(&self) {
        self.dirty.set(false);
        self.host_dirty.set(false);
    }

    pub fn active_editor_name(&self, snap: &ManagementSnapshot) -> Option<String> {
        let editing_id = self.draft_editing_id.get_untracked();
        let saved_name = editing_id.as_deref().and_then(|id| {
            snap.mcp
                .servers
                .iter()
                .find(|s| s.id.as_str() == id)
                .map(|s| s.display_name.trim().to_string())
                .filter(|name| !name.is_empty())
        });
        let draft_name = {
            let current = self.draft_name.get_untracked();
            let trimmed = current.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        };
        saved_name.or(draft_name)
    }

    /// Re-seed local Signals only when the host advances a session nonce.
    pub fn sync_from_snapshot(&self, snap: &ManagementSnapshot) {
        let mcp = &snap.mcp;
        let next_mode = if mcp.editor_open {
            McpRouteMode::Editor
        } else if mcp.import_open {
            McpRouteMode::Import
        } else if mcp.market_open && mcp.market_install_target.is_some() {
            McpRouteMode::InstallReview
        } else if mcp.market_open {
            McpRouteMode::Catalog
        } else {
            McpRouteMode::Installed
        };
        if self.route_mode.get_untracked() != next_mode {
            self.route_mode.set(next_mode);
        }
        if !mcp.editor_open {
            if self.dirty.get_untracked() {
                self.dirty.set(false);
            }
            if self.host_dirty.get_untracked() {
                self.host_dirty.set(false);
            }
        } else if self.host_dirty.get_untracked() != mcp.dirty {
            self.host_dirty.set(mcp.dirty);
        }
        if self.editor_nonce.get_untracked() != mcp.editor_nonce {
            self.editor_nonce.set(mcp.editor_nonce);
            self.draft_baseline.set(mcp.editor_init.clone());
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
            self.dirty.set(false);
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

/// Live-snapshot MCP workbench router that keeps the catalog/installed search
/// bar stably mounted across snapshot updates so typing and continuous
/// backspacing never lose keyboard focus.
#[allow(clippy::too_many_arguments)]
pub fn render_mcp_workbench_live(
    snap_sig: Signal<Arc<ManagementSnapshot>>,
    local: McpLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    root_width: Signal<f32>,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    dynamic(move || {
        let mode = local.route_mode.get();
        let detail_id = local.detail_id.get();

        match mode {
            McpRouteMode::Editor => {
                return bind_card_grid_reveal_slot(
                    view().size_full().child(editor::render_mcp_editor_live(
                        snap_sig,
                        local,
                        confirm_modal,
                        locale,
                        theme,
                        bridge.clone(),
                    )),
                    0,
                )
                .into_element();
            }
            McpRouteMode::Import | McpRouteMode::InstallReview => {
                let b = bridge.clone();
                return bind_card_grid_reveal_slot(
                    view().size_full().child(dynamic(move || {
                        let snap = snap_sig.get();
                        let w = root_width.get();
                        render_mcp_workbench(snap, local, confirm_modal, w, theme, b.clone())
                    })),
                    0,
                )
                .into_element();
            }
            McpRouteMode::Installed if detail_id.is_some() => {
                let b = bridge.clone();
                return bind_card_grid_reveal_slot(
                    view().size_full().child(dynamic(move || {
                        let snap = snap_sig.get();
                        let w = root_width.get();
                        render_mcp_workbench(snap, local, confirm_modal, w, theme, b.clone())
                    })),
                    0,
                )
                .into_element();
            }
            McpRouteMode::Catalog | McpRouteMode::Installed => {}
        }

        let in_catalog = mode == McpRouteMode::Catalog;
        let b_import = bridge.clone();
        let b_new = bridge.clone();

        let header_slot = dynamic(move || {
            let snap = snap_sig.get();
            let installed_count = snap.mcp.servers.len();
            let summary = Some(if installed_count > 0 {
                locale.tr_fmt(
                    "{n} installed · stdio & HTTP/SSE",
                    "已安装 {n} 个 · 支持本地 stdio 与远程服务",
                    "已安裝 {n} 個 · 支援本機 stdio 與遠端服務",
                    &[("n", installed_count.to_string())],
                )
            } else {
                locale
                    .tr(
                        "Connect local stdio and remote HTTP/SSE tool servers",
                        "连接本地 stdio 与远程 HTTP/SSE 工具服务器",
                        "連接本機 stdio 與遠端 HTTP/SSE 工具伺服器",
                    )
                    .to_string()
            });
            let bi = b_import.clone();
            let bn = b_new.clone();
            workbench_section_header(
                locale.tr("MCP Servers", "MCP 服务器", "MCP 伺服器"),
                summary,
                vec![
                    view()
                        .tooltip(tonal_tooltip(
                            locale.tr("Import existing MCP", "导入现有 MCP", "匯入現有 MCP"),
                            theme,
                        ))
                        .child(secondary_btn(
                            locale.tr("Import", "导入", "匯入"),
                            Some(icons::import()),
                            false,
                            false,
                            30.0,
                            theme,
                            move || bi.send(ManagementCommand::OpenMcpImport),
                        ))
                        .into_element(),
                    accent_cta_btn(
                        locale.tr("New server", "新建服务", "新增服務"),
                        Some(icons::plus()),
                        false,
                        30.0,
                        theme,
                        move || bn.send(ManagementCommand::OpenMcpEditor { server_id: None }),
                    ),
                ],
                theme,
            )
            .into_element()
        });

        let b_space = bridge.clone();
        let b_filter = bridge.clone();
        let left_controls = dynamic(move || {
            let snap = snap_sig.get();
            let installed_count = snap.mcp.servers.len();
            let installed_label = if installed_count > 0 {
                format!(
                    "{} {}",
                    locale.tr("Installed", "已安装", "已安裝"),
                    installed_count
                )
            } else {
                locale.tr("Installed", "已安装", "已安裝").to_string()
            };
            let active_space = if in_catalog { 0 } else { 1 };
            let bs = b_space.clone();
            let space_switcher = segmented_control(
                vec![
                    SegmentItem::text(locale.tr("Catalog", "目录", "目錄")),
                    SegmentItem::text(installed_label),
                ],
                active_space,
                false,
                32.0,
                false,
                theme,
                move |idx| {
                    local.detail_id.set(None);
                    if idx == 0 {
                        bs.send(ManagementCommand::OpenMcpMarket);
                    } else {
                        bs.send(ManagementCommand::CloseMcpMarket);
                    }
                },
            );

            let transport_chips: AnyElement = if in_catalog {
                let bf = b_filter.clone();
                let active_transport = mcp_transport_chip_id(snap.mcp.market_transport);
                pill_filter_bar(
                    mcp_transport_chip_items(locale),
                    active_transport,
                    theme,
                    move |id| {
                        bf.send(ManagementCommand::SetMcpMarketTransport {
                            transport: parse_mcp_transport_chip(&id),
                        });
                    },
                )
            } else {
                let active_transport = mcp_transport_chip_id(local.installed_transport.get());
                pill_filter_bar(
                    mcp_transport_chip_items(locale),
                    active_transport,
                    theme,
                    move |id| local.installed_transport.set(parse_mcp_transport_chip(&id)),
                )
            };

            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .child(space_switcher)
                .child(toolbar_divider(theme))
                .child(transport_chips)
                .into_element()
        })
        .into_element();

        // Stably mounted search control — never torn down by snapshot refreshes.
        let search_control: AnyElement = if in_catalog {
            let b_change = bridge.clone();
            let b_submit = bridge.clone();
            view()
                .w(px(252.0))
                .flex_shrink_0()
                .child(search_bar_submit(
                    local.market_query,
                    locale.tr("Search MCP catalog", "搜索 MCP 目录", "搜尋 MCP 目錄"),
                    false,
                    32.0,
                    theme,
                    move |val| {
                        b_change.send(ManagementCommand::McpMarketQueryChanged {
                            query: val,
                            immediate: false,
                        });
                    },
                    move |val| {
                        b_submit.send(ManagementCommand::McpMarketQueryChanged {
                            query: val,
                            immediate: true,
                        });
                    },
                ))
                .into_element()
        } else {
            view()
                .w(px(252.0))
                .flex_shrink_0()
                .child(search_bar(
                    local.installed_search,
                    locale.tr("Filter installed", "筛选已安装", "篩選已安裝"),
                    false,
                    32.0,
                    theme,
                    move |val| local.installed_search.set(val),
                ))
                .into_element()
        };

        let toolbar_dock = workbench_toolbar_dock(left_controls, search_control);

        let b_body = bridge.clone();
        let main_body = dynamic(move || {
            let snap = snap_sig.get();
            let width = root_width.get();
            let grid_inner_width =
                (width.min(WORKBENCH_STAGE_MAX_WIDTH) - STAGE_HORIZONTAL_PADDING * 2.0).max(0.0);
            let columns = card_grid_columns(grid_inner_width);
            if in_catalog {
                market::render_mcp_market_content(&snap, columns, theme, b_body.clone())
            } else {
                render_mcp_installed_list(&snap, local, columns, theme, b_body.clone())
            }
        });

        let stage_content = view()
            .w_full()
            .pt(px(22.0))
            .pb(px(48.0))
            .flex_col()
            .gap(px(16.0))
            .child(header_slot)
            .child(toolbar_dock)
            .child(view().w_full().pt(px(2.0)).child(main_body));

        scroll()
            .size_full()
            .min_h(px(0.0))
            .child(centered_stage(
                WORKBENCH_STAGE_MAX_WIDTH,
                STAGE_HORIZONTAL_PADDING,
                stage_content,
            ))
            .into_element()
    })
    .into_element()
}

/// Top-level single-canvas MCP workbench router.
pub fn render_mcp_workbench(
    snap: Arc<ManagementSnapshot>,
    local: McpLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    workbench_width: f32,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    if snap.mcp.editor_open {
        return editor::render_mcp_editor(&snap, local, confirm_modal, theme, bridge);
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

    let installed_count = snap.mcp.servers.len();
    let summary = Some(if installed_count > 0 {
        locale.tr_fmt(
            "{n} installed · stdio & HTTP/SSE",
            "已安装 {n} 个 · 支持本地 stdio 与远程服务",
            "已安裝 {n} 個 · 支援本機 stdio 與遠端服務",
            &[("n", installed_count.to_string())],
        )
    } else {
        locale
            .tr(
                "Connect local stdio and remote HTTP/SSE tool servers",
                "连接本地 stdio 与远程 HTTP/SSE 工具服务器",
                "連接本機 stdio 與遠端 HTTP/SSE 工具伺服器",
            )
            .to_string()
    });

    let header_row = workbench_section_header(
        locale.tr("MCP Servers", "MCP 服务器", "MCP 伺服器"),
        summary,
        vec![
            view()
                .tooltip(tonal_tooltip(
                    locale.tr("Import existing MCP", "导入现有 MCP", "匯入現有 MCP"),
                    theme,
                ))
                .child(secondary_btn(
                    locale.tr("Import", "导入", "匯入"),
                    Some(icons::import()),
                    false,
                    false,
                    30.0,
                    theme,
                    move || b_import.send(ManagementCommand::OpenMcpImport),
                ))
                .into_element(),
            accent_cta_btn(
                locale.tr("New server", "新建服务", "新增服務"),
                Some(icons::plus()),
                false,
                30.0,
                theme,
                move || b_new.send(ManagementCommand::OpenMcpEditor { server_id: None }),
            ),
        ],
        theme,
    );

    let installed_label = if installed_count > 0 {
        format!(
            "{} {}",
            locale.tr("Installed", "已安装", "已安裝"),
            installed_count
        )
    } else {
        locale.tr("Installed", "已安装", "已安裝").to_string()
    };
    let active_space = if in_catalog { 0 } else { 1 };
    let b_space = bridge.clone();
    let space_switcher = segmented_control(
        vec![
            SegmentItem::text(locale.tr("Catalog", "目录", "目錄")),
            SegmentItem::text(installed_label),
        ],
        active_space,
        false,
        32.0,
        false,
        theme,
        move |idx| {
            local.detail_id.set(None);
            if idx == 0 {
                b_space.send(ManagementCommand::OpenMcpMarket);
            } else {
                b_space.send(ManagementCommand::CloseMcpMarket);
            }
        },
    );

    let transport_chips: AnyElement = if in_catalog {
        let active_transport = mcp_transport_chip_id(snap.mcp.market_transport);
        let b_filter = bridge.clone();
        pill_filter_bar(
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
            pill_filter_bar(
                mcp_transport_chip_items(locale),
                active_transport,
                theme,
                move |id| local.installed_transport.set(parse_mcp_transport_chip(&id)),
            )
        })
        .into_element()
    };

    let search_control: AnyElement = if in_catalog {
        let b_change = bridge.clone();
        let b_submit = bridge.clone();
        view()
            .w(px(252.0))
            .flex_shrink_0()
            .child(search_bar_submit(
                local.market_query,
                locale.tr("Search MCP catalog", "搜索 MCP 目录", "搜尋 MCP 目錄"),
                false,
                32.0,
                theme,
                move |val| {
                    b_change.send(ManagementCommand::McpMarketQueryChanged {
                        query: val,
                        immediate: false,
                    });
                },
                move |val| {
                    b_submit.send(ManagementCommand::McpMarketQueryChanged {
                        query: val,
                        immediate: true,
                    });
                },
            ))
            .into_element()
    } else {
        view()
            .w(px(252.0))
            .flex_shrink_0()
            .child(search_bar(
                local.installed_search,
                locale.tr("Filter installed", "筛选已安装", "篩選已安裝"),
                false,
                32.0,
                theme,
                move |val| local.installed_search.set(val),
            ))
            .into_element()
    };

    let left_controls = view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(8.0))
        .child(space_switcher)
        .child(toolbar_divider(theme))
        .child(transport_chips)
        .into_element();

    let toolbar_dock = workbench_toolbar_dock(left_controls, search_control);

    let main_body = if in_catalog {
        market::render_mcp_market_content(snap, columns, theme, bridge)
    } else {
        render_mcp_installed_list(snap, local, columns, theme, bridge)
    };

    let stage_content = view()
        .w_full()
        .pt(px(22.0))
        .pb(px(48.0))
        .flex_col()
        .gap(px(16.0))
        .child(header_row)
        .child(toolbar_dock)
        .child(view().w_full().pt(px(2.0)).child(main_body));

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
        FilterChipItem::new("remote", locale.tr("Remote", "远程", "遠端")),
        FilterChipItem::new("local", locale.tr("Local", "本地", "本機")),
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

fn render_mcp_installed_list(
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
            let skeletons: Vec<AnyElement> =
                (0..3).map(|_| catalog_card_skeleton(theme)).collect();
            return card_grid(skeletons, columns, 16.0).into_element();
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
                    .child(accent_cta_btn(
                        locale.tr("Browse catalog", "浏览目录", "瀏覽目錄"),
                        None,
                        false,
                        32.0,
                        theme,
                        move || b_catalog.send(ManagementCommand::OpenMcpMarket),
                    ))
                    .child(secondary_btn(
                        locale.tr("Add manually", "手动添加", "手動新增"),
                        Some(icons::plus()),
                        false,
                        false,
                        32.0,
                        theme,
                        move || b_new.send(ManagementCommand::OpenMcpEditor { server_id: None }),
                    ))
                    .into_element();

                return reveal_block(
                    empty_state(
                        icons::plug(),
                        locale.tr("No MCP servers installed", "尚未安装 MCP 服务器", "尚未安裝 MCP 伺服器"),
                        Some(
                            locale
                                .tr(
                                    "Install from the registry, import from local agents, or add a custom stdio / HTTP server.",
                                    "可从目录一键安装、导入本地 Agent 已有配置，或手动新建自定义 MCP 服务器。",
                                    "可從目錄一鍵安裝、匯入本機 Agent 已有設定，或手動新增自訂 MCP 伺服器。",
                                )
                                .to_string(),
                        ),
                        Some(cta),
                        theme,
                    ),
                    2,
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
            return reveal_block(
                empty_state(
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
                ),
                2,
            );
        }

        let cards: Vec<AnyElement> = filtered
            .iter()
            .map(|server| {
                render_mcp_installed_card(&snap, server, local, theme, bridge.clone())
            })
            .collect();

        card_grid(cards, columns, 16.0).into_element()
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

    let endpoint = mcp_server_endpoint_summary(server);
    let mut body = view()
        .w_full()
        .min_w(px(0.0))
        .min_h(px(40.0))
        .flex_col()
        .gap(px(6.0));
    if !endpoint.is_empty() {
        body = body.child(
            text(endpoint)
                .w_full()
                .min_w(px(0.0))
                .text_size(px(11.5))
                .font_family(SharedString::from("monospace"))
                .text_color(theme.fg_secondary)
                .truncate(),
        );
    } else if let Some(desc) = server
        .description
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        body = body.child(
            text(desc.to_string())
                .w_full()
                .min_w(px(0.0))
                .text_size(px(12.0))
                .text_color(theme.fg_secondary)
                .truncate(),
        );
    }
    if !enabled_agents.is_empty() {
        body = body.child(agent_logo_cluster(&enabled_agents, &snap.agents, theme));
    } else {
        body = body.child(
            text(locale.tr("No agents enabled", "未分配给 Agent", "未分配給 Agent"))
                .text_size(px(11.5))
                .text_color(theme.fg_muted),
        );
    }

    let footer_meta = card_footer_meta_text(
        format!(
            "{} · {}",
            i18n::mcp_transport_label(server.transport_kind),
            i18n::mcp_scope_label(server.scope_kind, locale),
        ),
        false,
        None,
        theme,
    );

    let status_el = status_pill(
        i18n::mcp_status_label(server.status, locale),
        status_tone,
        true,
        theme,
    )
    .into_element();

    let icon = resource_mark_slot(icon_uri, icons::plug(), 36.0, theme).into_element();
    let id_click = id;
    catalog_card_frame(
        icon,
        server.display_name.clone(),
        None,
        None,
        None,
        body.into_element(),
        footer_meta,
        status_el,
        theme,
        move || {
            local.detail_id.set(Some(id_click.clone()));
            bridge.send(ManagementCommand::SelectMcpServer {
                id: id_click.clone(),
            });
        },
    )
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

    let enabled_agent_ids: Vec<String> = server
        .agent_matrix
        .iter()
        .filter(|m| m.enabled)
        .map(|m| m.agent_id.as_str().to_string())
        .collect();

    let id_edit = server_id.clone();
    let b_edit = bridge.clone();
    let id_val = server_id.clone();
    let b_val = bridge.clone();
    let id_del = server_id.clone();
    let name_del = server.display_name.clone();

    let bar_actions = vec![
        secondary_btn(
            locale.tr("Edit", "编辑", "編輯"),
            Some(icons::pencil()),
            busy,
            false,
            28.0,
            theme,
            move || {
                b_edit.send(ManagementCommand::OpenMcpEditor {
                    server_id: Some(id_edit.clone()),
                })
            },
        ),
        secondary_btn(
            if validating {
                locale.tr("Validating", "验证中", "驗證中")
            } else {
                locale.tr("Validate", "验证", "驗證")
            },
            Some(icons::activity()),
            busy,
            false,
            28.0,
            theme,
            move || b_val.send(ManagementCommand::ValidateMcpServer { id: id_val.clone() }),
        ),
        danger_btn(
            locale.tr("Delete", "删除", "刪除"),
            Some(icons::trash()),
            false,
            busy,
            28.0,
            theme,
            move || {
                confirm_modal.set(Some(ConfirmModalState::DeleteMcp {
                    id: id_del.clone(),
                    name: name_del.clone(),
                }));
            },
        ),
    ];

    let bar = workbench_breadcrumb_bar(
        locale.tr("MCP Servers", "MCP 服务器", "MCP 伺服器"),
        server.display_name.clone(),
        Some(
            status_pill(
                i18n::mcp_status_label(server.status, locale),
                status_tone,
                true,
                theme,
            )
            .into_element(),
        ),
        bar_actions,
        DETAIL_STAGE_MAX_WIDTH,
        STAGE_HORIZONTAL_PADDING,
        theme,
        move || local.detail_id.set(None),
    );

    let endpoint = mcp_server_endpoint_summary(server);
    let market_id = mcp_market_entry_id(&server.tags);
    let source_fact = if market_id.is_some() {
        locale.tr("Marketplace", "市场安装", "市集安裝")
    } else {
        locale.tr("Custom", "手动配置", "手動設定")
    };
    let mut specs = vec![
        DetailSpecItem::custom(
            locale.tr("Agents", "启用 Agent", "啟用 Agent"),
            facts_agents_summary(&enabled_agent_ids, &snap.agents, locale, theme),
        ),
        DetailSpecItem::text(
            locale.tr("Runtime", "运行方式", "執行方式"),
            i18n::mcp_runtime_mode_label(server.transport_kind, locale),
            false,
            theme,
        ),
        DetailSpecItem::text(
            locale.tr("Scope", "作用域", "作用域"),
            i18n::mcp_scope_label(server.scope_kind, locale),
            false,
            theme,
        ),
        DetailSpecItem::text(
            locale.tr("Source", "来源", "來源"),
            source_fact,
            false,
            theme,
        ),
    ];

    if server.transport_kind == McpServerTransportKind::Stdio {
        if let Some(cmd) = server
            .command
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            specs.push(DetailSpecItem::text(
                locale.tr("Command", "启动命令", "啟動指令"),
                cmd,
                true,
                theme,
            ));
        }
    } else if let Some(host) = server.url.as_deref().and_then(extract_url_host) {
        specs.push(DetailSpecItem::text(
            locale.tr("Host", "服务域名", "服務網域"),
            host,
            true,
            theme,
        ));
    }

    specs.push(DetailSpecItem::text(
        locale.tr("Config", "配置项", "設定項"),
        format_mcp_server_params_summary(server, locale),
        false,
        theme,
    ));

    if let Some(updated) = format_epoch_ms_date(server.updated_at_ms) {
        specs.push(DetailSpecItem::text(
            locale.tr("Updated", "更新日期", "更新日期"),
            updated,
            false,
            theme,
        ));
    }

    let tags = user_facing_tags(&server.tags);
    if !tags.is_empty() {
        specs.push(DetailSpecItem::text(
            locale.tr("Tags", "标签", "標籤"),
            tags.join(" · "),
            false,
            theme,
        ));
    }

    let meta_line = if let Some(entry_id) = market_id {
        format!(
            "MCP · {} · {entry_id}",
            i18n::mcp_runtime_mode_label(server.transport_kind, locale)
        )
    } else {
        format!(
            "MCP · {} · {}",
            i18n::mcp_runtime_mode_label(server.transport_kind, locale),
            i18n::mcp_scope_label(server.scope_kind, locale),
        )
    };

    let identity_plate = detail_identity_plate(
        resource_mark_slot(icon_uri, icons::plug(), 48.0, theme).into_element(),
        server.display_name.clone(),
        None,
        Some(meta_line),
        server.description.clone(),
        specs,
        theme,
    );

    let mut stage = view()
        .w_full()
        .pt(px(20.0))
        .pb(px(56.0))
        .flex_col()
        .gap(px(18.0))
        .child(identity_plate);

    let mut cfg_rows: Vec<AnyElement> = vec![kv_row(
        locale.tr("Transport", "传输方式", "傳輸方式"),
        i18n::mcp_transport_label(server.transport_kind),
        true,
        theme,
    )];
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

    stage = stage.child(section_card(
        Some(locale.tr("Connection", "连接配置", "連線設定")),
        Some(if server.transport_kind == McpServerTransportKind::Stdio {
            locale.tr(
                "Launched as a local stdio subprocess when an enabled agent connects.",
                "由已启用的 Agent 按需作为本机 stdio 子进程启动。",
                "由已啟用的 Agent 依需求作為本機 stdio 子處理程序啟動。",
            )
        } else {
            locale.tr(
                "Connects over remote MCP transport without spawning a local server process.",
                "通过远程 MCP 协议连接服务端点，无需在本机启动服务进程。",
                "透過遠端 MCP 協定連接服務端點，無需在本機啟動服務處理程序。",
            )
        }),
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

    stage = stage.child(agent_enablement_matrix_card(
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
