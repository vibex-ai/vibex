//! Centered single-canvas NSH Agents workbench: 1–3 column grouped status card
//! overview, 920px centered detail sub-view with breadcrumb navigation, built-in
//! tool switches, custom ACP Agent creator, installation & version management,
//! native credentials & authentication, and model sources.

pub mod auth;
pub mod custom_agent;
pub mod install;
pub mod sources;

use std::collections::BTreeMap;
use std::sync::Arc;

use nsh_base::button;
use nsh_core::prelude::*;
use vibex_core::{AgentBuiltinTool, AgentManagedInstallStatus};
use vibex_nsh_ui::{
    NshLocale, NshTheme, UnderlineTabItem, brand_mark_slot, breadcrumb_header, callout_banner,
    card_grid, card_grid_columns, centered_stage, clamp_card_summary, danger_btn, empty_state,
    icons, muted_pill, primary_btn, search_bar, secondary_btn, section_card, skeleton_bar,
    status_badge, toggle_switch, tonal_card, tonal_tile, tonal_tooltip, with_alpha, workbench_card,
    workbench_underline_tabs,
};

use crate::{
    bridge::{
        AgentBuiltinToolAction, AgentBuiltinToolState, AgentSidebarItem, ManagementBridge,
        ManagementCommand, ManagementSnapshot, SelectedAgentDetailView, agent_matches_search,
    },
    overlays::ConfirmModalState,
    shared::{DETAIL_STAGE_MAX_WIDTH, STAGE_HORIZONTAL_PADDING, WORKBENCH_STAGE_MAX_WIDTH},
};

/// Local reactive Signals owned by the NSH Agents workbench.
#[derive(Clone, Copy)]
pub struct AgentsLocalState {
    pub search_query: Signal<String>,
    pub active_tab: Signal<usize>,
    pub updates_only: Signal<bool>,
    pub custom_nonce: Signal<u64>,
    pub custom_id: Signal<String>,
    pub custom_label: Signal<String>,
    pub custom_description: Signal<String>,
    pub custom_command: Signal<String>,
    pub custom_args: Signal<String>,
    pub custom_env: Signal<String>,
    pub auth_agent_id: Signal<Option<String>>,
    pub auth_env_values: Signal<BTreeMap<String, String>>,
    pub callback_nonce: Signal<u64>,
    pub callback_url: Signal<String>,
}

impl AgentsLocalState {
    pub fn init() -> Self {
        Self {
            search_query: signal(String::new()),
            active_tab: signal(0),
            updates_only: signal(false),
            custom_nonce: signal(0),
            custom_id: signal(String::new()),
            custom_label: signal(String::new()),
            custom_description: signal(String::new()),
            custom_command: signal(String::new()),
            custom_args: signal(String::new()),
            custom_env: signal(String::new()),
            auth_agent_id: signal(None),
            auth_env_values: signal(BTreeMap::new()),
            callback_nonce: signal(0),
            callback_url: signal(String::new()),
        }
    }

    pub fn sync_from_snapshot(&self, snap: &ManagementSnapshot) {
        let agents = &snap.agents_section;
        if self.custom_nonce.get_untracked() != agents.custom_agent_editor_nonce {
            self.custom_nonce.set(agents.custom_agent_editor_nonce);
            self.custom_id.set(String::new());
            self.custom_label.set(String::new());
            self.custom_description.set(String::new());
            self.custom_command.set(String::new());
            self.custom_args.set(String::new());
            self.custom_env.set(String::new());
        }

        if self.auth_agent_id.get_untracked() != agents.selected_agent_id {
            self.auth_agent_id.set(agents.selected_agent_id.clone());
            self.auth_env_values.set(BTreeMap::new());
            self.callback_url.set(String::new());
        }

        if let Some(handoff) = agents
            .selected_detail
            .as_ref()
            .and_then(|d| d.auth.browser_handoff.as_ref())
            && self.callback_nonce.get_untracked() != handoff.nonce
        {
            self.callback_nonce.set(handoff.nonce);
            self.callback_url.set(String::new());
        }

        if self.updates_only.get_untracked() && !agents.items.iter().any(has_agent_update) {
            self.updates_only.set(false);
        }
    }
}

/// Returns true when an Agent belongs to the pinned "Enabled" group on the
/// overview grid.
pub fn is_agent_enabled_group(item: &AgentSidebarItem) -> bool {
    item.added && item.enabled
}

/// Returns true when a managed Agent has an available runtime update.
pub fn has_agent_update(item: &AgentSidebarItem) -> bool {
    item.managed_status == AgentManagedInstallStatus::UpdateAvailable
}

/// Filter visible Agent overview items by search query, tab selection, and
/// optional updates-only filter.
pub fn filter_agent_items<'a>(
    items: &'a [AgentSidebarItem],
    query: &str,
    enabled_only: bool,
    updates_only: bool,
) -> Vec<&'a AgentSidebarItem> {
    items
        .iter()
        .filter(|item| !enabled_only || is_agent_enabled_group(item))
        .filter(|item| !updates_only || has_agent_update(item))
        .filter(|item| agent_matches_search(item, query))
        .collect()
}

/// Partition filtered Agent items into the pinned "Enabled" group and the
/// secondary "Available Agents" group while preserving the host sort order.
pub fn partition_agent_groups<'a>(
    items: &[&'a AgentSidebarItem],
) -> (Vec<&'a AgentSidebarItem>, Vec<&'a AgentSidebarItem>) {
    let mut enabled = Vec::new();
    let mut available = Vec::new();
    for item in items {
        if is_agent_enabled_group(item) {
            enabled.push(*item);
        } else {
            available.push(*item);
        }
    }
    (enabled, available)
}

/// Build a concise 2-line summary for an Agent overview card.
pub fn agent_card_summary(item: &AgentSidebarItem, locale: NshLocale) -> String {
    if let Some(desc) = item
        .description
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return clamp_card_summary(desc, 96);
    }

    let fallback = if item.is_custom {
        locale.tr(
            "Custom ACP executable registered locally for Vibex sessions.",
            "本地注册的自定义 ACP 可执行程序，可用于 Vibex 会话。",
            "本機註冊的自訂 ACP 可執行程式，可用於 Vibex 工作階段。",
        )
    } else if item.managed {
        locale.tr(
            "Vibex-managed ACP agent with automatic runtime installation and updates.",
            "由 Vibex 托管的 ACP Agent，支持运行时自动安装与版本更新。",
            "由 Vibex 託管的 ACP Agent，支援執行階段自動安裝與版本更新。",
        )
    } else {
        locale.tr(
            "Local CLI coding agent integrated via the Agent Client Protocol.",
            "通过 ACP 协议接入的本地 CLI 编程 Agent。",
            "透過 ACP 協定接入的本機 CLI 程式開發 Agent。",
        )
    };
    clamp_card_summary(fallback, 96)
}

/// Top-level single-canvas router for the Agents section:
/// - Custom ACP Agent creator (`920px` centered stage)
/// - Agent detail workbench (`920px` centered stage with `← Agents` breadcrumb)
/// - Default Agents overview card grid (`1120px` centered stage)
pub fn render_agents_workbench(
    snap: ManagementSnapshot,
    local: AgentsLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    workbench_width: f32,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let agents = &snap.agents_section;

    // Branch 1: Custom ACP Agent creator
    if agents.custom_agent_editor_open {
        return render_custom_agent_stage(&snap, local, theme, bridge);
    }

    // Branch 2: Centered 920px Agent detail sub-view
    if agents.detail_open {
        return render_agent_detail_stage(&snap, local, confirm_modal, theme, bridge);
    }

    // Branch 3: Default 1120px centered Agent overview card grid
    render_agents_overview(&snap, local, workbench_width, theme, bridge)
}

fn render_agents_overview(
    snap: &ManagementSnapshot,
    local: AgentsLocalState,
    workbench_width: f32,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let agents = snap.agents_section.clone();
    let grid_inner_width =
        (workbench_width.min(WORKBENCH_STAGE_MAX_WIDTH) - STAGE_HORIZONTAL_PADDING * 2.0).max(0.0);
    let columns = card_grid_columns(grid_inner_width);

    let total_count = agents.items.len();
    let enabled_count = agents
        .items
        .iter()
        .filter(|item| is_agent_enabled_group(item))
        .count();
    let update_count = agents
        .items
        .iter()
        .filter(|item| has_agent_update(item))
        .count();

    let b_custom = bridge.clone();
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
                    text(locale.tr("Agents", "Agents", "Agents"))
                        .text_size(px(19.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg),
                )
                .child(
                    text(locale.tr(
                        "Enable built-in or custom ACP agents, manage runtime updates, credentials, and model sources.",
                        "启用内置或自定义 ACP Agent，统一管理运行时更新、原生凭证与模型来源。",
                        "啟用內建或自訂 ACP Agent，統一管理執行階段更新、原生憑證與模型來源。",
                    ))
                    .text_size(px(12.5))
                    .text_color(theme.fg_muted),
                ),
        )
        .child(primary_btn(
            locale.tr("Add custom Agent", "添加自定义 Agent", "新增自訂 Agent"),
            Some(icons::plus()),
            agents.busy,
            32.0,
            theme,
            move || b_custom.send(ManagementCommand::OpenCustomAgentEditor),
        ));

    let active_tab_sig = local.active_tab;
    let updates_only_sig = local.updates_only;
    let search_sig = local.search_query;

    let search = view().w(px(256.0)).flex_shrink_0().child(search_bar(
        search_sig,
        locale.tr("Search Agents...", "搜索 Agent...", "搜尋 Agent..."),
        false,
        32.0,
        theme,
        move |v| search_sig.set(v),
    ));

    let tool_band = dynamic(move || {
        let active_tab = active_tab_sig.get();
        let updates_only = updates_only_sig.get();

        let tabs = workbench_underline_tabs(
            vec![
                UnderlineTabItem::new(locale.tr("All", "全部", "全部"))
                    .with_badge(total_count.to_string()),
                UnderlineTabItem::new(locale.tr("Enabled", "已启用", "已啟用"))
                    .with_badge(enabled_count.to_string()),
            ],
            active_tab,
            theme,
            move |idx| active_tab_sig.set(idx),
        );

        let mut left_controls = view()
            .flex_row()
            .items_center()
            .flex_wrap()
            .gap(px(12.0))
            .child(tabs);

        if update_count > 0 {
            let pill_bg = if updates_only {
                with_alpha(theme.success, if theme.dark { 0.22 } else { 0.14 })
            } else {
                theme.tile_surface
            };
            let pill_hover = if updates_only {
                with_alpha(theme.success, if theme.dark { 0.28 } else { 0.18 })
            } else {
                theme.surface_hover
            };
            let pill_border = if updates_only {
                with_alpha(theme.success, if theme.dark { 0.45 } else { 0.36 })
            } else {
                theme.tile_border
            };
            let pill_fg = if updates_only {
                theme.success
            } else {
                theme.fg_secondary
            };
            let label = locale.tr_fmt(
                "Updates ({count})",
                "有更新 ({count})",
                "有更新 ({count})",
                &[("count", update_count.to_string())],
            );

            left_controls = left_controls.child(
                button()
                    .on_press(move || updates_only_sig.set(!updates_only))
                    .h(px(26.0))
                    .px(px(10.0))
                    .rounded_full()
                    .bg(pill_bg)
                    .border_1()
                    .border_color(pill_border)
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .transition_colors()
                    .duration(110.0)
                    .ease_out()
                    .hover(move |s| s.bg(pill_hover))
                    .child(
                        view()
                            .size(px(6.0))
                            .rounded_full()
                            .flex_shrink_0()
                            .bg(theme.success),
                    )
                    .child(
                        text(label)
                            .text_size(px(11.5))
                            .font_weight(if updates_only {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .tabular_nums()
                            .text_color(pill_fg),
                    ),
            );
        }

        view()
            .w_full()
            .pb(px(10.0))
            .border_b_1()
            .border_color(theme.divider_border)
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(left_controls)
            .child(search.clone())
            .into_element()
    });

    let agents_for_grid = agents.clone();
    let bridge_for_grid = bridge.clone();
    let grid_body = dynamic(move || {
        let query = search_sig.get();
        let active_tab = active_tab_sig.get();
        let updates_only = updates_only_sig.get();
        let enabled_only = active_tab == 1;

        if agents_for_grid.loading && agents_for_grid.items.is_empty() {
            return render_agents_grid_skeleton(columns, theme);
        }

        let filtered =
            filter_agent_items(&agents_for_grid.items, &query, enabled_only, updates_only);
        if filtered.is_empty() {
            let has_filters = !query.trim().is_empty() || updates_only || enabled_only;
            let action = if has_filters {
                Some(secondary_btn(
                    locale.tr("Reset filters", "重置筛选", "重設篩選"),
                    None,
                    false,
                    true,
                    30.0,
                    theme,
                    move || {
                        search_sig.set(String::new());
                        updates_only_sig.set(false);
                        active_tab_sig.set(0);
                    },
                ))
            } else {
                let b_add = bridge_for_grid.clone();
                Some(primary_btn(
                    locale.tr(
                        "Add custom ACP Agent",
                        "添加自定义 ACP Agent",
                        "新增自訂 ACP Agent",
                    ),
                    Some(icons::plus()),
                    agents_for_grid.busy,
                    30.0,
                    theme,
                    move || b_add.send(ManagementCommand::OpenCustomAgentEditor),
                ))
            };

            let (title, desc) = if enabled_only && query.trim().is_empty() && !updates_only {
                (
                    locale.tr(
                        "No enabled Agents yet",
                        "暂无已启用的 Agent",
                        "尚無已啟用的 Agent",
                    ),
                    locale.tr(
                        "Switch to All to enable a built-in Agent or register a custom ACP executable.",
                        "切换到「全部」即可启用内置 Agent，或添加自定义 ACP 可执行程序。",
                        "切換至「全部」即可啟用內建 Agent，或新增自訂 ACP 可執行程式。",
                    ),
                )
            } else {
                (
                    locale.tr(
                        "No matching Agents",
                        "未找到匹配的 Agent",
                        "找不到符合的 Agent",
                    ),
                    locale.tr(
                        "Try adjusting your search query or filters, or add a custom ACP Agent.",
                        "尝试调整搜索词或筛选条件，或新建自定义 ACP Agent。",
                        "請嘗試調整搜尋詞或篩選條件，或新增自訂 ACP Agent。",
                    ),
                )
            };

            return empty_state(icons::bot(), title, Some(desc.to_string()), action, theme);
        }

        if enabled_only {
            let cards: Vec<AnyElement> = filtered
                .iter()
                .map(|item| {
                    render_agent_status_card(
                        item,
                        agents_for_grid.busy,
                        locale,
                        theme,
                        bridge_for_grid.clone(),
                    )
                })
                .collect();
            return card_grid(cards, columns, 14.0).into_element();
        }

        let (enabled_group, available_group) = partition_agent_groups(&filtered);
        let mut sections = view().w_full().flex_col().gap(px(22.0));

        if !enabled_group.is_empty() {
            let cards: Vec<AnyElement> = enabled_group
                .iter()
                .map(|item| {
                    render_agent_status_card(
                        item,
                        agents_for_grid.busy,
                        locale,
                        theme,
                        bridge_for_grid.clone(),
                    )
                })
                .collect();
            sections = sections.child(
                view()
                    .w_full()
                    .flex_col()
                    .gap(px(10.0))
                    .child(render_agent_group_heading(
                        locale.tr("Enabled", "已启用", "已啟用"),
                        enabled_group.len(),
                        theme.success,
                        theme,
                    ))
                    .child(card_grid(cards, columns, 14.0)),
            );
        }

        if !available_group.is_empty() {
            let cards: Vec<AnyElement> = available_group
                .iter()
                .map(|item| {
                    render_agent_status_card(
                        item,
                        agents_for_grid.busy,
                        locale,
                        theme,
                        bridge_for_grid.clone(),
                    )
                })
                .collect();
            sections = sections.child(
                view()
                    .w_full()
                    .flex_col()
                    .gap(px(10.0))
                    .child(render_agent_group_heading(
                        locale.tr("Available Agents", "可用 Agents", "可用 Agents"),
                        available_group.len(),
                        theme.fg_muted,
                        theme,
                    ))
                    .child(card_grid(cards, columns, 14.0)),
            );
        }

        sections.into_element()
    });

    let mut stage = view().w_full().flex_col().gap(px(16.0));
    if let Some(err) = agents.error.as_deref() {
        stage = stage.child(callout_banner(
            icons::alert_triangle(),
            err.to_string(),
            theme.danger,
            None,
            theme,
        ));
    }
    if let Some(notice) = agents.notice.as_deref() {
        stage = stage.child(callout_banner(
            icons::check_circle(),
            notice.to_string(),
            theme.success,
            None,
            theme,
        ));
    }

    stage = stage.child(header_row).child(tool_band).child(grid_body);

    scroll()
        .size_full()
        .min_h(px(0.0))
        .child(centered_stage(
            WORKBENCH_STAGE_MAX_WIDTH,
            STAGE_HORIZONTAL_PADDING,
            stage,
        ))
        .into_element()
}

fn render_agent_group_heading(label: &str, count: usize, dot_color: Hsla, theme: NshTheme) -> View {
    view()
        .w_full()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(
            view()
                .size(px(7.0))
                .rounded_full()
                .flex_shrink_0()
                .bg(dot_color),
        )
        .child(
            text(label.to_string())
                .text_size(px(12.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg_secondary),
        )
        .child(muted_pill(count.to_string(), true, theme))
}

fn render_agent_status_card(
    item: &AgentSidebarItem,
    global_busy: bool,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let update_available = item.managed_status == AgentManagedInstallStatus::UpdateAvailable;
    let row_disabled = global_busy || item.pending;

    // Leading 36px hairline brand icon slot + single-line name + max 1 status badge
    let mut name_row = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(
            text(item.label.clone())
                .text_size(px(13.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg)
                .truncate(),
        );

    if update_available {
        let tip = locale.tr("Update available", "有可用更新", "有可用更新");
        name_row = name_row.child(
            view()
                .flex_shrink_0()
                .tooltip(tonal_tooltip(tip, theme))
                .child(status_badge(
                    locale.tr("Update", "可更新", "可更新"),
                    theme.success,
                )),
        );
    } else if item.is_custom {
        name_row = name_row.child(muted_pill(
            locale.tr("Custom", "自定义", "自訂"),
            false,
            theme,
        ));
    }

    let b_open_head = bridge.clone();
    let id_open_head = item.id.clone();
    let head_nav = button()
        .on_press(move || {
            b_open_head.send(ManagementCommand::SelectAgent {
                agent_id: id_open_head.clone(),
            });
        })
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .child(brand_mark_slot(&item.id, false, 36.0, 20.0, theme))
        .child(name_row);

    // Top-right independent control (sibling to nav button so clicks never bubble)
    let trailing: AnyElement = if !item.added {
        let b = bridge.clone();
        let id = item.id.clone();
        secondary_btn(
            locale.tr("Add", "添加", "新增"),
            Some(icons::plus()),
            row_disabled,
            true,
            26.0,
            theme,
            move || {
                b.send(ManagementCommand::SetAgentAdded {
                    agent_id: id.clone(),
                    added: true,
                });
            },
        )
    } else if item.show_install_prompt {
        let b = bridge.clone();
        let id = item.id.clone();
        secondary_btn(
            locale.tr("Install", "安装", "安裝"),
            None,
            row_disabled,
            true,
            26.0,
            theme,
            move || {
                b.send(ManagementCommand::ProbeAgent {
                    agent_id: id.clone(),
                });
            },
        )
    } else {
        let b = bridge.clone();
        let id = item.id.clone();
        let next = !item.enabled;
        toggle_switch(item.enabled, row_disabled, theme, move || {
            b.send(ManagementCommand::ToggleAgentEnabled {
                agent_id: id.clone(),
                enabled: next,
            });
        })
    };

    let header_row = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(head_nav)
        .child(view().flex_shrink_0().child(trailing));

    // Middle 2-line unclipped summary (clickable to enter detail)
    let b_open_body = bridge.clone();
    let id_open_body = item.id.clone();
    let summary_text = agent_card_summary(item, locale);
    let summary_area = button()
        .on_press(move || {
            b_open_body.send(ManagementCommand::SelectAgent {
                agent_id: id_open_body.clone(),
            });
        })
        .w_full()
        .flex_col()
        .items_start()
        .child(
            text(summary_text)
                .text_size(px(12.0))
                .line_height(px(19.0))
                .min_h(px(40.0))
                .pb(px(2.0))
                .text_color(theme.fg_muted),
        );

    // Bottom 11px engineering footnote: left = built-in tool icons (independent), right = config count / status
    let mut left_footnote = view().flex_row().items_center().gap(px(4.0));
    if item.added {
        for tool in &item.tools {
            left_footnote = left_footnote.child(render_compact_tool_icon(
                &item.id,
                item.enabled,
                tool,
                theme,
                bridge.clone(),
            ));
        }
    } else {
        let origin_label = if item.is_custom {
            locale.tr("Custom ACP", "自定义 ACP", "自訂 ACP")
        } else if item.managed {
            locale.tr("Vibex managed", "Vibex 托管", "Vibex 託管")
        } else {
            locale.tr("Local CLI", "本地 CLI", "本機 CLI")
        };
        left_footnote = left_footnote.child(
            text(origin_label)
                .text_size(px(11.0))
                .text_color(theme.fg_muted)
                .truncate(),
        );
    }

    let right_meta = if item.supports_model_providers && item.added {
        locale.tr_fmt(
            "{count} configs",
            "{count} 个配置",
            "{count} 個設定",
            &[("count", item.provider_profile_count.to_string())],
        )
    } else {
        item.status_label.clone()
    };

    let footer_row = view()
        .w_full()
        .pt(px(10.0))
        .border_t_1()
        .border_color(theme.divider_border)
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(left_footnote)
        .child(
            text(right_meta)
                .text_size(px(11.0))
                .tabular_nums()
                .text_color(theme.fg_muted)
                .truncate(),
        );

    workbench_card(theme)
        .p(px(14.0))
        .gap(px(10.0))
        .child(header_row)
        .child(summary_area)
        .child(footer_row)
        .into_element()
}

fn render_compact_tool_icon(
    agent_id: &str,
    agent_enabled: bool,
    tool: &AgentBuiltinToolState,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let icon_src = match tool.tool {
        AgentBuiltinTool::Browser => icons::globe(),
        AgentBuiltinTool::Computer => icons::monitor(),
        AgentBuiltinTool::Phone => icons::smartphone(),
    };
    let active = agent_enabled && tool.enabled;
    let fg = if active {
        theme.primary
    } else {
        theme.fg_muted
    };
    let pill_bg = if active {
        with_alpha(theme.primary, if theme.dark { 0.18 } else { 0.11 })
    } else {
        theme.tile_surface
    };
    let pill_border = if active {
        with_alpha(theme.primary, if theme.dark { 0.34 } else { 0.24 })
    } else {
        theme.tile_border
    };
    let hover_pill = theme.surface_hover;
    let aid = agent_id.to_string();
    let tool_kind = tool.tool;
    let next_enabled = !tool.enabled;
    let action = tool.action;
    let disabled = !agent_enabled || matches!(action, AgentBuiltinToolAction::None);
    let tip = tool.tooltip.clone();

    let btn = button()
        .disabled(disabled)
        .on_press(move || match action {
            AgentBuiltinToolAction::Toggle => {
                bridge.send(ManagementCommand::ToggleAgentBuiltinTool {
                    agent_id: aid.clone(),
                    tool: tool_kind,
                    enabled: next_enabled,
                });
            }
            AgentBuiltinToolAction::OpenComputerSettings => {
                bridge.send(ManagementCommand::OpenComputerSettings);
            }
            AgentBuiltinToolAction::None => {}
        })
        .size(px(22.0))
        .rounded(px(6.0))
        .bg(pill_bg)
        .border_1()
        .border_color(pill_border)
        .flex_row()
        .items_center()
        .justify_center()
        .transition_colors()
        .duration(110.0)
        .ease_out()
        .hover(move |s| s.bg(hover_pill))
        .child(svg(icon_src).size(px(12.0)).text_color(fg));

    view()
        .tooltip(tonal_tooltip(tip, theme))
        .child(btn)
        .into_element()
}

fn render_custom_agent_stage(
    snap: &ManagementSnapshot,
    local: AgentsLocalState,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let agents = &snap.agents_section;
    let b_back = bridge.clone();

    let mut stage = view()
        .w_full()
        .flex_col()
        .gap(px(16.0))
        .child(breadcrumb_header(
            vec![
                format!("← {}", locale.tr("Agents", "Agents", "Agents")),
                locale
                    .tr(
                        "Add custom ACP Agent",
                        "添加自定义 ACP Agent",
                        "新增自訂 ACP Agent",
                    )
                    .to_string(),
            ],
            None,
            theme,
            move |idx| {
                if idx == 0 {
                    b_back.send(ManagementCommand::CloseCustomAgentEditor);
                }
            },
        ));

    if let Some(err) = agents.error.as_deref() {
        stage = stage.child(callout_banner(
            icons::alert_triangle(),
            err.to_string(),
            theme.danger,
            None,
            theme,
        ));
    }
    if let Some(notice) = agents.notice.as_deref() {
        stage = stage.child(callout_banner(
            icons::check_circle(),
            notice.to_string(),
            theme.success,
            None,
            theme,
        ));
    }

    stage = stage.child(custom_agent::render_custom_agent_editor(
        local,
        agents.busy,
        locale,
        theme,
        bridge,
    ));

    scroll()
        .size_full()
        .min_h(px(0.0))
        .child(centered_stage(
            DETAIL_STAGE_MAX_WIDTH,
            STAGE_HORIZONTAL_PADDING,
            stage,
        ))
        .into_element()
}

fn render_agent_detail_stage(
    snap: &ManagementSnapshot,
    local: AgentsLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let agents = &snap.agents_section;

    let current_label = agents
        .selected_detail
        .as_ref()
        .map(|d| d.label.clone())
        .unwrap_or_else(|| {
            locale
                .tr("Agent details", "Agent 详情", "Agent 詳情")
                .to_string()
        });

    let b_back = bridge.clone();
    let mut stage = view()
        .w_full()
        .flex_col()
        .gap(px(16.0))
        .child(breadcrumb_header(
            vec![
                format!("← {}", locale.tr("Agents", "Agents", "Agents")),
                current_label,
            ],
            None,
            theme,
            move |idx| {
                if idx == 0 {
                    b_back.send(ManagementCommand::CloseAgentDetail);
                }
            },
        ));

    // Inline error / notice callouts
    if let Some(err) = agents.error.as_deref() {
        stage = stage.child(callout_banner(
            icons::alert_triangle(),
            err.to_string(),
            theme.danger,
            None,
            theme,
        ));
    }
    if let Some(notice) = agents.notice.as_deref() {
        stage = stage.child(callout_banner(
            icons::check_circle(),
            notice.to_string(),
            theme.success,
            None,
            theme,
        ));
    }

    // First-load skeleton (gated on empty first load)
    if agents.loading && !agents.details_ready {
        stage = stage.child(render_agent_detail_skeleton(theme));
        return wrap_detail_centered(stage);
    }

    let Some(detail) = agents.selected_detail.as_ref() else {
        let b_return = bridge;
        stage = stage.child(empty_state(
            icons::bot(),
            locale.tr("Agent not found", "未找到此 Agent", "找不到此 Agent"),
            Some(
                locale
                    .tr(
                        "Return to the Agents overview grid to pick an Agent.",
                        "返回 Agents 总览页重新选择一个 Agent。",
                        "返回 Agents 總覽頁重新選擇一個 Agent。",
                    )
                    .to_string(),
            ),
            Some(secondary_btn(
                locale.tr("Back to Agents", "返回 Agents", "返回 Agents"),
                Some(icons::chevron_left()),
                false,
                true,
                30.0,
                theme,
                move || b_return.send(ManagementCommand::CloseAgentDetail),
            )),
            theme,
        ));
        return wrap_detail_centered(stage);
    };

    // Identity hero card (with status, toggle, and custom-Agent delete action)
    stage = stage.child(render_agent_identity_hero(
        detail,
        agents.busy,
        confirm_modal,
        locale,
        theme,
        bridge.clone(),
    ));

    // Installation or rollback in progress
    if detail.installation_pending {
        stage = stage.child(render_install_loading_card(detail, theme));
        return wrap_detail_centered(stage);
    }

    // Not added yet
    if !detail.added {
        if detail.managed {
            stage = stage.child(install::render_agent_install_card(
                detail,
                confirm_modal,
                locale,
                theme,
                bridge,
            ));
        } else {
            let b = bridge;
            let id = detail.id.clone();
            stage = stage.child(empty_state(
                icons::bot(),
                locale.tr("Agent not added yet", "尚未添加此 Agent", "尚未新增此 Agent"),
                Some(
                    locale
                        .tr(
                            "Add this Agent to configure its runtime, native credentials, and model sources.",
                            "添加此 Agent 后即可配置其运行时、原生凭证与模型来源。",
                            "新增此 Agent 後即可設定其執行階段、原生憑證與模型來源。",
                        )
                        .to_string(),
                ),
                Some(primary_btn(
                    locale.tr("Add Agent", "添加 Agent", "新增 Agent"),
                    Some(icons::plus()),
                    agents.busy,
                    30.0,
                    theme,
                    move || {
                        b.send(ManagementCommand::SetAgentAdded {
                            agent_id: id.clone(),
                            added: true,
                        });
                    },
                )),
                theme,
            ));
        }
        return wrap_detail_centered(stage);
    }

    // Built-in tools strip (Web / Computer / Phone) inside the detail workbench
    if !detail.tools.is_empty() {
        stage = stage.child(render_agent_builtin_tools_card(
            detail,
            locale,
            theme,
            bridge.clone(),
        ));
    }

    // Installation + Native credentials + (optional) Model Sources
    stage = stage.child(install::render_agent_install_card(
        detail,
        confirm_modal,
        locale,
        theme,
        bridge.clone(),
    ));

    stage = stage.child(auth::render_agent_auth_card(
        detail,
        local,
        locale,
        theme,
        bridge.clone(),
    ));

    if detail.supports_model_providers {
        stage = stage.child(sources::render_agent_sources_card(
            detail,
            confirm_modal,
            locale,
            theme,
            bridge,
        ));
    }

    wrap_detail_centered(stage)
}

fn render_agent_identity_hero(
    detail: &SelectedAgentDetailView,
    global_busy: bool,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let subtitle = detail.description.clone().unwrap_or_else(|| {
        locale
            .tr(
                "Agent settings and runtime configuration",
                "Agent 设置与运行配置",
                "Agent 設定與執行配置",
            )
            .to_string()
    });

    let badge_color = if detail.enabled && detail.added {
        theme.success
    } else if detail.added {
        theme.warning
    } else {
        theme.fg_muted
    };

    let mut title_row = view()
        .flex_row()
        .items_center()
        .flex_wrap()
        .gap(px(8.0))
        .child(
            text(detail.label.clone())
                .text_size(px(17.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg)
                .truncate(),
        )
        .child(status_badge(detail.status_label.clone(), badge_color));

    if detail.install.managed_status == AgentManagedInstallStatus::UpdateAvailable {
        title_row = title_row.child(status_badge(
            locale.tr("Update available", "有可用更新", "有可用更新"),
            theme.success,
        ));
    } else if detail.is_custom {
        title_row = title_row.child(muted_pill(
            locale.tr("Custom", "自定义", "自訂"),
            false,
            theme,
        ));
    }

    let disabled = global_busy || detail.mutating;
    let mut actions = view()
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .flex_shrink_0();

    if !detail.added {
        let b = bridge.clone();
        let id = detail.id.clone();
        actions = actions.child(primary_btn(
            locale.tr("Add Agent", "添加 Agent", "新增 Agent"),
            Some(icons::plus()),
            disabled,
            30.0,
            theme,
            move || {
                b.send(ManagementCommand::SetAgentAdded {
                    agent_id: id.clone(),
                    added: true,
                });
            },
        ));
    } else if detail.show_install_prompt {
        let b = bridge.clone();
        let id = detail.id.clone();
        actions = actions.child(secondary_btn(
            locale.tr("Install", "安装", "安裝"),
            None,
            disabled,
            true,
            30.0,
            theme,
            move || {
                b.send(ManagementCommand::ProbeAgent {
                    agent_id: id.clone(),
                });
            },
        ));
    } else {
        let b = bridge;
        let id = detail.id.clone();
        let next = !detail.enabled;
        actions = actions.child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(
                    text(if detail.enabled {
                        locale.tr("Enabled", "已启用", "已啟用")
                    } else {
                        locale.tr("Disabled", "已停用", "已停用")
                    })
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if detail.enabled {
                        theme.fg
                    } else {
                        theme.fg_muted
                    }),
                )
                .child(toggle_switch(detail.enabled, disabled, theme, move || {
                    b.send(ManagementCommand::ToggleAgentEnabled {
                        agent_id: id.clone(),
                        enabled: next,
                    });
                })),
        );
    }

    if detail.is_custom {
        let id = detail.id.clone();
        let name = detail.label.clone();
        actions = actions.child(danger_btn(
            locale.tr("Delete", "删除", "刪除"),
            Some(icons::trash()),
            false,
            disabled,
            28.0,
            theme,
            move || {
                confirm_modal.set(Some(ConfirmModalState::DeleteCustomAgent {
                    id: id.clone(),
                    name: name.clone(),
                }));
            },
        ));
    }

    tonal_card(theme)
        .p(px(16.0))
        .child(
            view()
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
                        .flex_row()
                        .items_center()
                        .gap(px(12.0))
                        .child(brand_mark_slot(&detail.id, false, 44.0, 24.0, theme))
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex_col()
                                .gap(px(4.0))
                                .child(title_row)
                                .child(
                                    text(subtitle)
                                        .text_size(px(12.0))
                                        .line_height(px(18.0))
                                        .text_color(theme.fg_muted),
                                ),
                        ),
                )
                .child(actions),
        )
        .into_element()
}

fn render_agent_builtin_tools_card(
    detail: &SelectedAgentDetailView,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let mut tile_row = view()
        .w_full()
        .p(px(12.0))
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(10.0));

    for tool in &detail.tools {
        let (icon_src, label) = match tool.tool {
            AgentBuiltinTool::Browser => {
                (icons::globe(), locale.tr("Web Browser", "浏览器", "瀏覽器"))
            }
            AgentBuiltinTool::Computer => (
                icons::monitor(),
                locale.tr("Computer Use", "桌面操控", "桌面操控"),
            ),
            AgentBuiltinTool::Phone => (
                icons::smartphone(),
                locale.tr("Phone Screen", "手机投屏", "手機投屏"),
            ),
        };
        let active = detail.enabled && tool.enabled;
        let aid = detail.id.clone();
        let tool_kind = tool.tool;
        let next_enabled = !tool.enabled;
        let action = tool.action;
        let b_tool = bridge.clone();
        let disabled =
            !detail.enabled || detail.mutating || matches!(action, AgentBuiltinToolAction::None);

        let control: AnyElement = match action {
            AgentBuiltinToolAction::OpenComputerSettings => secondary_btn(
                locale.tr("Setup", "去配置", "去設定"),
                None,
                !detail.enabled || detail.mutating,
                true,
                24.0,
                theme,
                move || {
                    b_tool.send(ManagementCommand::OpenComputerSettings);
                },
            ),
            _ => toggle_switch(active, disabled, theme, move || {
                b_tool.send(ManagementCommand::ToggleAgentBuiltinTool {
                    agent_id: aid.clone(),
                    tool: tool_kind,
                    enabled: next_enabled,
                });
            }),
        };

        let tile = tonal_tile(theme)
            .flex_1()
            .min_w(px(210.0))
            .px(px(12.0))
            .py(px(10.0))
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .tooltip(tonal_tooltip(tool.tooltip.clone(), theme))
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        view()
                            .size(px(26.0))
                            .rounded(px(7.0))
                            .bg(if active {
                                with_alpha(theme.primary, if theme.dark { 0.18 } else { 0.11 })
                            } else {
                                theme.card_surface
                            })
                            .border_1()
                            .border_color(if active {
                                with_alpha(theme.primary, if theme.dark { 0.34 } else { 0.24 })
                            } else {
                                theme.tile_border
                            })
                            .flex_shrink_0()
                            .flex_row()
                            .items_center()
                            .justify_center()
                            .child(svg(icon_src).size(px(13.5)).text_color(if active {
                                theme.primary
                            } else {
                                theme.fg_muted
                            })),
                    )
                    .child(
                        text(label)
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg)
                            .truncate(),
                    ),
            )
            .child(control);

        tile_row = tile_row.child(tile);
    }

    section_card(
        Some(locale.tr("Built-in tools", "内置工具", "內建工具")),
        Some(locale.tr(
            "Control which Vibex built-in capabilities are exposed to this Agent.",
            "控制向此 Agent 开放哪些 Vibex 内置能力。",
            "控制向此 Agent 開放哪些 Vibex 內建能力。",
        )),
        None,
        vec![tile_row.into_element()],
        theme,
    )
    .into_element()
}

fn render_install_loading_card(detail: &SelectedAgentDetailView, theme: NshTheme) -> AnyElement {
    tonal_card(theme)
        .p(px(18.0))
        .gap(px(10.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .child(
                    view()
                        .size(px(34.0))
                        .rounded(px(9.0))
                        .bg(with_alpha(theme.primary, 0.14))
                        .flex_shrink_0()
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .child(
                            svg(icons::download())
                                .size(px(16.0))
                                .text_color(theme.primary),
                        ),
                )
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_col()
                        .gap(px(3.0))
                        .child(
                            text(detail.installation_pending_title.clone())
                                .text_size(px(13.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg),
                        )
                        .child(
                            text(detail.installation_pending_subtitle.clone())
                                .text_size(px(12.0))
                                .text_color(theme.fg_muted),
                        ),
                ),
        )
        .child(skeleton_bar(None, 6.0, theme))
        .into_element()
}

fn render_agents_grid_skeleton(columns: usize, theme: NshTheme) -> AnyElement {
    let cards: Vec<AnyElement> = (0..6)
        .map(|_| {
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
                                .flex_col()
                                .gap(px(6.0))
                                .child(skeleton_bar(Some(120.0), 13.0, theme))
                                .child(skeleton_bar(Some(72.0), 10.0, theme)),
                        ),
                )
                .child(skeleton_bar(None, 12.0, theme))
                .child(skeleton_bar(Some(180.0), 12.0, theme))
                .into_element()
        })
        .collect();
    card_grid(cards, columns, 14.0).into_element()
}

fn render_agent_detail_skeleton(theme: NshTheme) -> AnyElement {
    let mut col = view().w_full().flex_col().gap(px(14.0));
    for _ in 0..3 {
        col = col.child(
            tonal_card(theme)
                .p(px(14.0))
                .gap(px(10.0))
                .child(skeleton_bar(Some(180.0), 14.0, theme))
                .child(
                    tonal_tile(theme)
                        .p(px(12.0))
                        .gap(px(8.0))
                        .child(skeleton_bar(Some(260.0), 12.0, theme))
                        .child(skeleton_bar(Some(160.0), 10.0, theme)),
                ),
        );
    }
    col.into_element()
}

fn wrap_detail_centered(content: View) -> AnyElement {
    scroll()
        .size_full()
        .min_h(px(0.0))
        .child(centered_stage(
            DETAIL_STAGE_MAX_WIDTH,
            STAGE_HORIZONTAL_PADDING,
            content,
        ))
        .into_element()
}
