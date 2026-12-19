//! Centered single-canvas Agents workbench: calm 1–3 column overview grid with
//! segmented mode toggle + inverted category filter pills, open-canvas detail
//! hero with hairline-divided 4-column facts strip and asymmetric 2-column
//! inspector layout, plus Custom ACP Agent creator.

pub mod auth;
pub mod custom_agent;
pub mod install;
pub mod sources;

use std::collections::BTreeMap;
use std::sync::Arc;

use nsh_core::prelude::*;
use vibex_core::{AgentBuiltinTool, AgentManagedInstallStatus};
use vibex_nsh_ui::{
    FactItem, FilterChipItem, NshLocale, NshTheme, SegmentItem, accent_cta_btn, brand_mark_slot,
    callout_banner, card_grid, card_grid_columns, centered_stage, clamp_card_summary, danger_btn,
    empty_state, facts_strip, grouped_list_card, icons, muted_pill, outline_action_btn,
    pill_filter_bar, quiet_back_btn, search_bar, secondary_btn, section_heading, segmented_control,
    skeleton_bar, status_badge, status_pill, toggle_switch, tonal_card, tonal_tile, tonal_tooltip,
    with_alpha,
};

use crate::{
    bridge::{
        AgentBuiltinToolAction, AgentSidebarItem, ManagementBridge, ManagementCommand,
        ManagementSnapshot, SelectedAgentDetailView, agent_matches_search,
    },
    overlays::ConfirmModalState,
    shared::{
        DETAIL_STAGE_MAX_WIDTH, STAGE_HORIZONTAL_PADDING, WORKBENCH_STAGE_MAX_WIDTH,
        asymmetric_detail_columns, card_summary_text, catalog_card_frame, catalog_card_skeleton,
        detail_hero_header,
    },
};

/// Category filter for the Agents overview grid.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AgentCategoryFilter {
    #[default]
    All,
    Managed,
    LocalCli,
    Custom,
    Updates,
}

impl AgentCategoryFilter {
    fn as_id(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Managed => "managed",
            Self::LocalCli => "local",
            Self::Custom => "custom",
            Self::Updates => "updates",
        }
    }

    fn from_id(id: &str) -> Self {
        match id {
            "managed" => Self::Managed,
            "local" => Self::LocalCli,
            "custom" => Self::Custom,
            "updates" => Self::Updates,
            _ => Self::All,
        }
    }
}

/// Local reactive Signals owned by the Agents workbench.
#[derive(Clone, Copy)]
pub struct AgentsLocalState {
    pub search_query: Signal<String>,
    /// `0` = All Agents, `1` = Enabled only
    pub active_tab: Signal<usize>,
    pub category_filter: Signal<AgentCategoryFilter>,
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
            category_filter: signal(AgentCategoryFilter::All),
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

        if self.category_filter.get_untracked() == AgentCategoryFilter::Updates
            && !agents.items.iter().any(has_agent_update)
        {
            self.category_filter.set(AgentCategoryFilter::All);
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

fn matches_category(item: &AgentSidebarItem, category: AgentCategoryFilter) -> bool {
    match category {
        AgentCategoryFilter::All => true,
        AgentCategoryFilter::Managed => item.managed && !item.is_custom,
        AgentCategoryFilter::LocalCli => !item.managed && !item.is_custom,
        AgentCategoryFilter::Custom => item.is_custom,
        AgentCategoryFilter::Updates => has_agent_update(item),
    }
}

/// Partition filtered Agent items into the pinned "Enabled" group and the
/// secondary "Available" group while preserving the host sort order.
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

fn agent_card_subtitle(item: &AgentSidebarItem, locale: NshLocale) -> String {
    let origin = if item.is_custom {
        locale.tr("Custom ACP", "自定义 ACP", "自訂 ACP")
    } else if item.managed {
        locale.tr("Managed", "托管运行时", "託管執行階段")
    } else {
        locale.tr("Local CLI", "本地 CLI", "本機 CLI")
    };

    if item.added && item.supports_model_providers && item.provider_profile_count > 0 {
        let cfg = locale.tr_fmt(
            "{n} configs",
            "{n} 个配置",
            "{n} 個設定",
            &[("n", item.provider_profile_count.to_string())],
        );
        format!("{origin} · {cfg}")
    } else if item.added {
        format!("{origin} · {}", item.status_label)
    } else {
        origin.to_string()
    }
}

/// Top-level single-canvas router for the Agents section.
pub fn render_agents_workbench(
    snap: ManagementSnapshot,
    local: AgentsLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    workbench_width: f32,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let agents = &snap.agents_section;

    if agents.custom_agent_editor_open {
        return render_custom_agent_stage(&snap, local, theme, bridge);
    }

    if agents.detail_open {
        return render_agent_detail_stage(
            &snap,
            local,
            confirm_modal,
            workbench_width,
            theme,
            bridge,
        );
    }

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
    let has_custom = agents.items.iter().any(|item| item.is_custom);
    let has_local_cli = agents
        .items
        .iter()
        .any(|item| !item.managed && !item.is_custom);

    // Tier 1: Calm Page Header (clean title + secondary toolbar action)
    let b_custom = bridge.clone();
    let header_row = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(16.0))
        .child(
            text(locale.tr("Agents", "Agents", "Agents"))
                .text_size(px(24.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg),
        )
        .child(secondary_btn(
            locale.tr("Add custom Agent", "添加自定义 Agent", "新增自訂 Agent"),
            Some(icons::plus()),
            agents.busy,
            false,
            30.0,
            theme,
            move || b_custom.send(ManagementCommand::OpenCustomAgentEditor),
        ));

    // Tier 2: Space switcher (All | Enabled) + Search bar
    let active_tab_sig = local.active_tab;
    let category_sig = local.category_filter;
    let search_sig = local.search_query;

    let search = view().w(px(260.0)).flex_shrink_0().child(search_bar(
        search_sig,
        locale.tr("Search Agents", "搜索 Agent", "搜尋 Agent"),
        false,
        32.0,
        theme,
        move |v| search_sig.set(v),
    ));

    let control_bar = dynamic(move || {
        let active_tab = active_tab_sig.get();
        let enabled_label = if enabled_count > 0 {
            format!(
                "{} {}",
                locale.tr("Enabled", "已启用", "已啟用"),
                enabled_count
            )
        } else {
            locale.tr("Enabled", "已启用", "已啟用").to_string()
        };
        let switcher = segmented_control(
            vec![
                SegmentItem::text(locale.tr("All", "全部", "全部")),
                SegmentItem::text(enabled_label),
            ],
            active_tab,
            false,
            32.0,
            false,
            theme,
            move |idx| active_tab_sig.set(idx),
        );

        view()
            .w_full()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(switcher)
            .child(search.clone())
            .into_element()
    });

    // Tier 3: Borderless inverted category filter pills
    let category_bar = dynamic(move || {
        let active_cat = category_sig.get();
        let mut chips = vec![
            FilterChipItem::new("all", locale.tr("All", "全部", "全部")),
            FilterChipItem::new(
                "managed",
                locale.tr("Managed", "托管运行时", "託管執行階段"),
            ),
        ];
        if has_local_cli {
            chips.push(FilterChipItem::new(
                "local",
                locale.tr("Local CLI", "本地 CLI", "本機 CLI"),
            ));
        }
        if has_custom {
            chips.push(FilterChipItem::new(
                "custom",
                locale.tr("Custom", "自定义", "自訂"),
            ));
        }
        if update_count > 0 {
            chips.push(
                FilterChipItem::new("updates", locale.tr("Updates", "可更新", "可更新"))
                    .with_count(update_count),
            );
        }

        pill_filter_bar(chips, active_cat.as_id(), theme, move |id| {
            category_sig.set(AgentCategoryFilter::from_id(&id));
        })
    });

    let agents_for_grid = agents.clone();
    let bridge_for_grid = bridge.clone();
    let grid_body = dynamic(move || {
        let query = search_sig.get();
        let active_tab = active_tab_sig.get();
        let category = category_sig.get();
        let enabled_only = active_tab == 1;
        let updates_only = category == AgentCategoryFilter::Updates;

        if agents_for_grid.loading && agents_for_grid.items.is_empty() {
            return render_agents_grid_skeleton(columns, theme);
        }

        let filtered: Vec<&AgentSidebarItem> =
            filter_agent_items(&agents_for_grid.items, &query, enabled_only, updates_only)
                .into_iter()
                .filter(|item| matches_category(item, category))
                .collect();

        if filtered.is_empty() {
            let has_filters =
                !query.trim().is_empty() || category != AgentCategoryFilter::All || enabled_only;
            let action = if has_filters {
                Some(secondary_btn(
                    locale.tr("Reset filters", "重置筛选", "重設篩選"),
                    None,
                    false,
                    false,
                    30.0,
                    theme,
                    move || {
                        search_sig.set(String::new());
                        category_sig.set(AgentCategoryFilter::All);
                        active_tab_sig.set(0);
                    },
                ))
            } else {
                let b_add = bridge_for_grid.clone();
                Some(accent_cta_btn(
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

            let (title, desc) = if enabled_only && query.trim().is_empty() {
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
                        "Try adjusting your search or filter, or register a custom ACP Agent.",
                        "尝试调整搜索词或筛选条件，或添加自定义 ACP Agent。",
                        "請嘗試調整搜尋詞或篩選條件，或新增自訂 ACP Agent。",
                    ),
                )
            };

            return empty_state(icons::bot(), title, Some(desc.to_string()), action, theme);
        }

        // Searching or filtering into Enabled/Category shows one flat crisp grid
        if enabled_only || !query.trim().is_empty() || category != AgentCategoryFilter::All {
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
            return card_grid(cards, columns, 12.0).into_element();
        }

        let (enabled_group, available_group) = partition_agent_groups(&filtered);
        let mut sections = view().w_full().flex_col().gap(px(28.0));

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
                    .gap(px(12.0))
                    .child(section_heading(
                        locale.tr("Enabled", "已启用", "已啟用"),
                        Some(enabled_group.len().to_string()),
                        None,
                        None,
                        theme,
                    ))
                    .child(card_grid(cards, columns, 12.0)),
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
                    .gap(px(12.0))
                    .child(section_heading(
                        locale.tr("Available", "可添加", "可新增"),
                        Some(available_group.len().to_string()),
                        None,
                        None,
                        theme,
                    ))
                    .child(card_grid(cards, columns, 12.0)),
            );
        }

        sections.into_element()
    });

    let mut stage = view()
        .w_full()
        .pt(px(28.0))
        .pb(px(56.0))
        .flex_col()
        .gap(px(16.0));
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

    stage = stage
        .child(header_row)
        .child(control_bar)
        .child(category_bar)
        .child(view().w_full().pt(px(4.0)).child(grid_body));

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

fn render_agent_status_card(
    item: &AgentSidebarItem,
    global_busy: bool,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let update_available = has_agent_update(item);
    let row_disabled = global_busy || item.pending;

    let title_badge = update_available.then(|| {
        let tip = locale.tr("Update available", "有可用更新", "有可用更新");
        view()
            .tooltip(tonal_tooltip(tip, theme))
            .child(
                view()
                    .size(px(7.0))
                    .rounded_full()
                    .bg(theme.success)
                    .flex_shrink_0(),
            )
            .into_element()
    });

    let trailing: AnyElement = if !item.added {
        let b = bridge.clone();
        let id = item.id.clone();
        outline_action_btn(
            locale.tr("Add", "添加", "新增"),
            None,
            row_disabled,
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
        outline_action_btn(
            locale.tr("Install", "安装", "安裝"),
            None,
            row_disabled,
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

    let summary_text = agent_card_summary(item, locale);
    let body = card_summary_text(&summary_text, item.description.is_none(), theme);
    let subtitle = agent_card_subtitle(item, locale);
    let icon = brand_mark_slot(&item.id, false, 40.0, 22.0, theme).into_element();

    let id_open = item.id.clone();
    catalog_card_frame(
        icon,
        item.label.clone(),
        title_badge,
        subtitle,
        trailing,
        body,
        theme,
        move || {
            bridge.send(ManagementCommand::SelectAgent {
                agent_id: id_open.clone(),
            });
        },
    )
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
        .pt(px(24.0))
        .pb(px(48.0))
        .flex_col()
        .gap(px(16.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .child(quiet_back_btn(
                    locale.tr("Agents", "Agents", "Agents"),
                    theme,
                    move || b_back.send(ManagementCommand::CloseCustomAgentEditor),
                )),
        );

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
    workbench_width: f32,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let agents = &snap.agents_section;
    let inner_width =
        (workbench_width.min(DETAIL_STAGE_MAX_WIDTH) - STAGE_HORIZONTAL_PADDING * 2.0).max(0.0);

    let b_back = bridge.clone();
    let mut stage = view()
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
                    locale.tr("Agents", "Agents", "Agents"),
                    theme,
                    move || b_back.send(ManagementCommand::CloseAgentDetail),
                )),
        );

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
                        "Return to the Agents overview to pick an Agent.",
                        "返回 Agents 总览页重新选择一个 Agent。",
                        "返回 Agents 總覽頁重新選擇一個 Agent。",
                    )
                    .to_string(),
            ),
            Some(secondary_btn(
                locale.tr("Back to Agents", "返回 Agents", "返回 Agents"),
                Some(icons::chevron_left()),
                false,
                false,
                30.0,
                theme,
                move || b_return.send(ManagementCommand::CloseAgentDetail),
            )),
            theme,
        ));
        return wrap_detail_centered(stage);
    };

    // Open-canvas Hero Header
    stage = stage.child(render_agent_identity_hero(
        detail,
        agents.busy,
        confirm_modal,
        locale,
        theme,
        bridge.clone(),
    ));

    // Hairline-bounded 4-column Metadata Facts Strip
    let runtime_fact = match detail.install.current_version.as_deref() {
        Some(ver) if detail.managed => format!("{} v{ver}", locale.tr("Managed", "托管", "託管")),
        Some(ver) => format!("CLI v{ver}"),
        None if detail.is_custom => locale
            .tr("Custom ACP", "自定义 ACP", "自訂 ACP")
            .to_string(),
        None if detail.managed => locale
            .tr("Managed", "托管运行时", "託管執行階段")
            .to_string(),
        None => locale.tr("Local CLI", "本地 CLI", "本機 CLI").to_string(),
    };
    let sources_fact = if detail.supports_model_providers {
        locale.tr_fmt(
            "{p} providers · {r} routes",
            "{p} 配置 · {r} 路由组",
            "{p} 設定 · {r} 路由組",
            &[
                ("p", detail.provider_profiles.len().to_string()),
                ("r", detail.route_groups.len().to_string()),
            ],
        )
    } else {
        locale
            .tr("Built-in models", "内置模型", "內建模型")
            .to_string()
    };

    let status_tone = if detail.enabled && detail.added {
        theme.success
    } else if detail.added {
        theme.warning
    } else {
        theme.fg_muted
    };

    stage = stage.child(facts_strip(
        vec![
            FactItem::custom(
                locale.tr("Status", "运行状态", "執行狀態"),
                status_pill(detail.status_label.clone(), status_tone, true, theme),
            ),
            FactItem::text(
                locale.tr("Runtime", "运行时", "執行階段"),
                runtime_fact,
                false,
                theme,
            ),
            FactItem::text(
                locale.tr("Credentials", "原生账号", "原生帳號"),
                if detail.auth.status_label.is_empty() {
                    "—".to_string()
                } else {
                    detail.auth.status_label.clone()
                },
                false,
                theme,
            ),
            FactItem::text(
                locale.tr("Model sources", "模型来源", "模型來源"),
                sources_fact,
                false,
                theme,
            ),
        ],
        theme,
    ));

    if detail.installation_pending {
        stage = stage.child(render_install_loading_card(detail, theme));
        return wrap_detail_centered(stage);
    }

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
                Some(accent_cta_btn(
                    locale.tr("Add Agent", "添加 Agent", "新增 Agent"),
                    Some(icons::plus()),
                    agents.busy,
                    32.0,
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

    // Asymmetric 2-column body: main workflows on left, Installation/Version inspector on right
    let mut main_col = view().w_full().flex_col().gap(px(20.0));

    if !detail.tools.is_empty() {
        main_col = main_col.child(render_agent_builtin_tools_section(
            detail,
            locale,
            theme,
            bridge.clone(),
        ));
    }

    main_col = main_col.child(auth::render_agent_auth_card(
        detail,
        local,
        locale,
        theme,
        bridge.clone(),
    ));

    if detail.supports_model_providers {
        main_col = main_col.child(sources::render_agent_sources_card(
            detail,
            confirm_modal,
            locale,
            theme,
            bridge.clone(),
        ));
    }

    let side_col = install::render_agent_install_card(detail, confirm_modal, locale, theme, bridge);

    stage = stage.child(asymmetric_detail_columns(
        inner_width,
        main_col.into_element(),
        side_col,
    ));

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
    let origin = if detail.is_custom {
        locale.tr("Custom ACP Agent", "自定义 ACP Agent", "自訂 ACP Agent")
    } else if detail.managed {
        locale.tr("Vibex-managed ACP", "Vibex 托管 ACP", "Vibex 託管 ACP")
    } else {
        locale.tr("Local CLI Agent", "本地 CLI Agent", "本機 CLI Agent")
    };

    let title_badge = (detail.install.managed_status == AgentManagedInstallStatus::UpdateAvailable)
        .then(|| {
            status_badge(
                locale.tr("Update available", "可更新", "可更新"),
                theme.success,
            )
            .into_element()
        })
        .or_else(|| {
            detail.is_custom.then(|| {
                muted_pill(locale.tr("Custom", "自定义", "自訂"), false, theme).into_element()
            })
        });

    let disabled = global_busy || detail.mutating;
    let mut actions: Vec<AnyElement> = Vec::new();

    if !detail.added {
        let b = bridge.clone();
        let id = detail.id.clone();
        actions.push(accent_cta_btn(
            locale.tr("Add Agent", "添加 Agent", "新增 Agent"),
            Some(icons::plus()),
            disabled,
            32.0,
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
        actions.push(accent_cta_btn(
            locale.tr("Install", "安装", "安裝"),
            None,
            disabled,
            32.0,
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
        actions.push(
            view()
                .h(px(32.0))
                .px(px(10.0))
                .rounded(px(8.0))
                .bg(theme.card_surface)
                .border_1()
                .border_color(theme.card_border)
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
                }))
                .into_element(),
        );
    }

    if detail.is_custom {
        let id = detail.id.clone();
        let name = detail.label.clone();
        actions.push(danger_btn(
            locale.tr("Delete", "删除", "刪除"),
            Some(icons::trash()),
            false,
            disabled,
            32.0,
            theme,
            move || {
                confirm_modal.set(Some(ConfirmModalState::DeleteCustomAgent {
                    id: id.clone(),
                    name: name.clone(),
                }));
            },
        ));
    }

    let icon = brand_mark_slot(&detail.id, false, 56.0, 30.0, theme).into_element();
    detail_hero_header(
        icon,
        detail.label.clone(),
        title_badge,
        Some(origin.to_string()),
        detail.description.clone(),
        actions,
        theme,
    )
}

fn render_agent_builtin_tools_section(
    detail: &SelectedAgentDetailView,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let mut rows: Vec<AnyElement> = Vec::with_capacity(detail.tools.len());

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
                false,
                26.0,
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

        rows.push(
            view()
                .w_full()
                .px(px(16.0))
                .py(px(12.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_row()
                        .items_center()
                        .gap(px(12.0))
                        .child(
                            view()
                                .size(px(32.0))
                                .rounded(px(9.0))
                                .bg(if active {
                                    with_alpha(theme.info, if theme.dark { 0.16 } else { 0.10 })
                                } else {
                                    theme.tile_surface
                                })
                                .flex_shrink_0()
                                .flex_row()
                                .items_center()
                                .justify_center()
                                .child(svg(icon_src).size(px(15.0)).text_color(if active {
                                    theme.info
                                } else {
                                    theme.fg_muted
                                })),
                        )
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    text(label)
                                        .text_size(px(13.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.fg)
                                        .truncate(),
                                )
                                .child(
                                    text(tool.tooltip.clone())
                                        .text_size(px(11.5))
                                        .text_color(theme.fg_muted)
                                        .truncate(),
                                ),
                        ),
                )
                .child(view().flex_shrink_0().child(control))
                .into_element(),
        );
    }

    view()
        .w_full()
        .flex_col()
        .gap(px(10.0))
        .child(section_heading(
            locale.tr("Built-in tools", "内置能力", "內建能力"),
            None,
            None,
            None,
            theme,
        ))
        .child(grouped_list_card(rows, 60.0, theme))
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
                .gap(px(12.0))
                .child(
                    view()
                        .size(px(36.0))
                        .rounded(px(10.0))
                        .bg(theme.accent_cta_bg())
                        .flex_shrink_0()
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .child(
                            svg(icons::download())
                                .size(px(16.0))
                                .text_color(theme.accent_cta_fg()),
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
    let cards: Vec<AnyElement> = (0..6).map(|_| catalog_card_skeleton(theme)).collect();
    card_grid(cards, columns, 12.0).into_element()
}

fn render_agent_detail_skeleton(theme: NshTheme) -> AnyElement {
    let mut col = view().w_full().flex_col().gap(px(14.0));
    for _ in 0..3 {
        col = col.child(
            tonal_card(theme)
                .p(px(16.0))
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
