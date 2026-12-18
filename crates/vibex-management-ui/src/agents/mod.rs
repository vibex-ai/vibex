//! Borderless NSH Agents workspace: sidebar list, search, built-in tool toggles,
//! custom ACP Agent creator, sticky identity hero, installation & version,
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
    NshLocale, NshTheme, brand_mark_slot, callout_banner, empty_state, icon_btn, icons, mix_hsla,
    primary_btn, search_bar, secondary_btn, skeleton_bar, status_badge, toggle_switch, tonal_card,
    tonal_tile, tonal_tooltip, with_alpha,
};

use crate::{
    bridge::{
        AgentBuiltinToolAction, AgentSidebarItem, ManagementBridge, ManagementCommand,
        ManagementSnapshot, SelectedAgentDetailView, agent_matches_search,
    },
    overlays::ConfirmModalState,
    shared::resource_sidebar_skeleton,
};

/// Local reactive Signals owned by the NSH Agents view.
#[derive(Clone, Copy)]
pub struct AgentsLocalState {
    pub search_query: Signal<String>,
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
    }
}

/// Render the left master sidebar for the Agents section.
pub fn render_agents_sidebar(
    snap: ManagementSnapshot,
    local: AgentsLocalState,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let agents = &snap.agents_section;
    let query = local.search_query.get();

    let search = search_bar(
        local.search_query,
        locale.tr("Search Agents", "搜索 Agent", "搜尋 Agent"),
        false,
        32.0,
        theme,
        move |v| local.search_query.set(v),
    );

    let list_body: AnyElement = if agents.loading && agents.items.is_empty() {
        resource_sidebar_skeleton(5, theme)
    } else {
        let filtered: Vec<&AgentSidebarItem> = agents
            .items
            .iter()
            .filter(|item| agent_matches_search(item, &query))
            .collect();

        if filtered.is_empty() {
            empty_state(
                icons::bot(),
                locale.tr(
                    "No matching Agents",
                    "未找到匹配的 Agent",
                    "找不到符合的 Agent",
                ),
                Some(
                    locale
                        .tr(
                            "Try a different search term or add a custom ACP Agent below.",
                            "尝试更换关键词，或在下方添加自定义 ACP Agent。",
                            "請嘗試更換關鍵字，或在下方新增自訂 ACP Agent。",
                        )
                        .to_string(),
                ),
                None,
                theme,
            )
        } else {
            let mut col = view().w_full().flex_col().gap(px(6.0));
            for item in filtered {
                let selected = !agents.custom_agent_editor_open
                    && agents.selected_agent_id.as_deref() == Some(item.id.as_str());
                col = col.child(render_agent_sidebar_row(
                    item,
                    selected,
                    agents.busy,
                    locale,
                    theme,
                    bridge.clone(),
                ));
            }
            col.into_element()
        }
    };

    // Bottom "Add custom ACP Agent" tonal action tile
    let b_custom = bridge;
    let custom_active = agents.custom_agent_editor_open;
    let custom_bg = if custom_active {
        with_alpha(theme.primary, if theme.dark { 0.22 } else { 0.12 })
    } else {
        theme.nested_tile_bg()
    };
    let custom_hover = if custom_active {
        with_alpha(theme.primary, if theme.dark { 0.28 } else { 0.17 })
    } else {
        mix_hsla(custom_bg, theme.fg, if theme.dark { 0.08 } else { 0.045 })
    };
    let custom_fg = if custom_active {
        theme.primary
    } else {
        theme.fg
    };

    let custom_card = button()
        .on_press(move || b_custom.send(ManagementCommand::OpenCustomAgentEditor))
        .w_full()
        .p(px(10.0))
        .rounded(px(10.0))
        .bg(custom_bg)
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .transition_colors()
        .duration(110.0)
        .ease_out()
        .hover(move |s| s.bg(custom_hover))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .min_w(px(0.0))
                .child(svg(icons::plus()).size(px(14.0)).text_color(custom_fg))
                .child(
                    text(locale.tr(
                        "Add custom ACP Agent",
                        "添加自定义 ACP Agent",
                        "新增自訂 ACP Agent",
                    ))
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(custom_fg)
                    .truncate(),
                ),
        )
        .child(
            svg(icons::chevron_right())
                .size(px(13.0))
                .flex_shrink_0()
                .text_color(if custom_active {
                    theme.primary
                } else {
                    theme.fg_muted
                }),
        );

    view()
        .size_full()
        .bg(theme.sidebar_bg)
        .flex_col()
        .min_h(px(0.0))
        .child(
            view()
                .w_full()
                .flex_shrink_0()
                .px(px(12.0))
                .pt(px(14.0))
                .pb(px(10.0))
                .child(search),
        )
        .child(
            scroll().flex_1().min_h(px(0.0)).w_full().child(
                view()
                    .w_full()
                    .px(px(12.0))
                    .pb(px(14.0))
                    .flex_col()
                    .gap(px(10.0))
                    .child(list_body)
                    .child(custom_card),
            ),
        )
        .into_element()
}

fn render_agent_sidebar_row(
    item: &AgentSidebarItem,
    selected: bool,
    global_busy: bool,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let base_bg = if selected {
        with_alpha(theme.primary, if theme.dark { 0.20 } else { 0.12 })
    } else {
        theme.nested_tile_bg()
    };
    let hover_bg = if selected {
        with_alpha(theme.primary, if theme.dark { 0.26 } else { 0.17 })
    } else {
        mix_hsla(base_bg, theme.fg, if theme.dark { 0.08 } else { 0.045 })
    };
    let update_available = item.managed_status == AgentManagedInstallStatus::UpdateAvailable;
    let row_disabled = global_busy || item.pending;

    // Leading logo + label + update dot
    let mut name_row = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(
            text(item.label.clone())
                .text_size(px(12.5))
                .font_weight(if selected {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(if selected { theme.primary } else { theme.fg })
                .truncate(),
        );

    if update_available {
        let tip = locale.tr("Update available", "有可用更新", "有可用更新");
        name_row = name_row.child(
            view()
                .size(px(7.0))
                .rounded_full()
                .flex_shrink_0()
                .bg(theme.success)
                .tooltip(tonal_tooltip(tip, theme)),
        );
    }

    // Trailing control: + Add (not added) | Install (added & external missing) | Toggle switch
    let trailing: AnyElement = if !item.added {
        let b = bridge.clone();
        let id = item.id.clone();
        let tip = locale.tr("Add Agent", "添加 Agent", "新增 Agent");
        view()
            .tooltip(tonal_tooltip(tip, theme))
            .child(icon_btn(
                icons::plus(),
                26.0,
                14.0,
                theme.primary,
                row_disabled,
                theme,
                move || {
                    b.send(ManagementCommand::SetAgentAdded {
                        agent_id: id.clone(),
                        added: true,
                    });
                },
            ))
            .into_element()
    } else if item.show_install_prompt {
        let b = bridge.clone();
        let id = item.id.clone();
        secondary_btn(
            locale.tr("Install", "安装", "安裝"),
            None,
            row_disabled,
            false,
            24.0,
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

    // Main selectable top strip (only clickable when added, matching desktop contract)
    let logo_and_name = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .child(brand_mark_slot(&item.id, false, 34.0, 19.0, theme))
        .child(name_row);

    let top_left: AnyElement = if item.added || item.managed {
        let b_sel = bridge.clone();
        let id_sel = item.id.clone();
        button()
            .on_press(move || {
                b_sel.send(ManagementCommand::SelectAgent {
                    agent_id: id_sel.clone(),
                });
            })
            .flex_1()
            .min_w(px(0.0))
            .flex_row()
            .items_center()
            .child(logo_and_name)
            .into_element()
    } else {
        logo_and_name.into_element()
    };

    let mut card = view()
        .w_full()
        .p(px(10.0))
        .rounded(px(10.0))
        .bg(base_bg)
        .flex_col()
        .gap(px(8.0))
        .transition_colors()
        .duration(110.0)
        .ease_out()
        .hover(move |s| s.bg(hover_bg))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(top_left)
                .child(trailing),
        );

    // Footer row for added agents: built-in tool icons (when enabled) + right-aligned meta
    if item.added {
        let mut tool_strip = view().flex_row().items_center().gap(px(4.0));
        if item.enabled {
            for tool in &item.tools {
                let icon_src = match tool.tool {
                    AgentBuiltinTool::Browser => icons::globe(),
                    AgentBuiltinTool::Computer => icons::monitor(),
                    AgentBuiltinTool::Phone => icons::smartphone(),
                };
                let fg = if tool.enabled {
                    theme.primary
                } else {
                    theme.fg_muted
                };
                let pill_bg = if tool.enabled {
                    with_alpha(theme.primary, if theme.dark { 0.18 } else { 0.11 })
                } else {
                    rgba(0x00000000).into()
                };
                let hover_pill = theme.surface_hover;
                let aid = item.id.clone();
                let b_tool = bridge.clone();
                let tool_kind = tool.tool;
                let next_enabled = !tool.enabled;
                let action = tool.action;
                let tip = tool.tooltip.clone();

                let btn = button()
                    .disabled(matches!(action, AgentBuiltinToolAction::None))
                    .on_press(move || match action {
                        AgentBuiltinToolAction::Toggle => {
                            b_tool.send(ManagementCommand::ToggleAgentBuiltinTool {
                                agent_id: aid.clone(),
                                tool: tool_kind,
                                enabled: next_enabled,
                            });
                        }
                        AgentBuiltinToolAction::OpenComputerSettings => {
                            b_tool.send(ManagementCommand::OpenComputerSettings);
                        }
                        AgentBuiltinToolAction::None => {}
                    })
                    .size(px(22.0))
                    .rounded(px(6.0))
                    .bg(pill_bg)
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .hover(move |s| s.bg(hover_pill))
                    .child(svg(icon_src).size(px(12.5)).text_color(fg));

                tool_strip = tool_strip.child(view().tooltip(tonal_tooltip(tip, theme)).child(btn));
            }
        }

        let right_meta = if item.supports_model_providers {
            locale.tr_fmt(
                "{count} configs",
                "{count} 个配置",
                "{count} 個設定",
                &[("count", item.provider_profile_count.to_string())],
            )
        } else {
            item.status_label.clone()
        };

        card = card.child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(tool_strip)
                .child(
                    text(right_meta)
                        .text_size(px(11.0))
                        .tabular_nums()
                        .text_color(theme.fg_muted)
                        .truncate(),
                ),
        );
    }

    card.into_element()
}

/// Render the right detail workbench for the Agents section.
pub fn render_agents_detail(
    snap: ManagementSnapshot,
    local: AgentsLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let agents = &snap.agents_section;

    let mut content = view().w_full().max_w(px(900.0)).flex_col().gap(px(16.0));

    // Inline error / notice callouts
    if let Some(err) = agents.error.as_deref() {
        content = content.child(callout_banner(
            icons::alert_triangle(),
            err.to_string(),
            theme.danger,
            None,
            theme,
        ));
    }
    if let Some(notice) = agents.notice.as_deref() {
        content = content.child(callout_banner(
            icons::check_circle(),
            notice.to_string(),
            theme.success,
            None,
            theme,
        ));
    }

    // Branch 1: Custom ACP Agent creator
    if agents.custom_agent_editor_open {
        content = content.child(custom_agent::render_custom_agent_editor(
            local,
            agents.busy,
            locale,
            theme,
            bridge,
        ));
        return wrap_detail_scroll(content);
    }

    // Branch 2: First-load skeleton (gated on empty first load)
    if agents.loading && !agents.details_ready {
        content = content.child(render_agent_detail_skeleton(theme));
        return wrap_detail_scroll(content);
    }

    // Branch 3: No selected agent
    let Some(detail) = agents.selected_detail.as_ref() else {
        content = content.child(empty_state(
            icons::bot(),
            locale.tr("Select an Agent", "选择一个 Agent", "選擇一個 Agent"),
            Some(
                locale
                    .tr(
                        "Pick an Agent from the list to manage its installation, account sign-in, and model sources.",
                        "从左侧列表选择一个 Agent，管理其安装版本、账户认证与模型来源。",
                        "從左側清單選擇一個 Agent，管理其安裝版本、帳戶驗證與模型來源。",
                    )
                    .to_string(),
            ),
            None,
            theme,
        ));
        return wrap_detail_scroll(content);
    };

    // Sticky identity hero header
    let hero = render_agent_identity_hero(detail, locale, theme);

    // Branch 4: Installation or rollback in progress
    if detail.installation_pending {
        content = content.child(render_install_loading_card(detail, theme));
        return wrap_detail_with_sticky_hero(hero, content);
    }

    // Branch 5: Not added yet
    if !detail.added {
        if detail.managed {
            content = content.child(install::render_agent_install_card(
                detail,
                confirm_modal,
                locale,
                theme,
                bridge,
            ));
        } else {
            let b = bridge;
            let id = detail.id.clone();
            content = content.child(empty_state(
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
        return wrap_detail_with_sticky_hero(hero, content);
    }

    // Branch 6 & 7: Installation + Native credentials + (optional) Model Sources
    content = content.child(install::render_agent_install_card(
        detail,
        confirm_modal,
        locale,
        theme,
        bridge.clone(),
    ));

    content = content.child(auth::render_agent_auth_card(
        detail,
        local,
        locale,
        theme,
        bridge.clone(),
    ));

    if detail.supports_model_providers {
        content = content.child(sources::render_agent_sources_card(
            detail,
            confirm_modal,
            locale,
            theme,
            bridge,
        ));
    }

    wrap_detail_with_sticky_hero(hero, content)
}

fn render_agent_identity_hero(
    detail: &SelectedAgentDetailView,
    locale: NshLocale,
    theme: NshTheme,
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

    view()
        .w_full()
        .flex_shrink_0()
        .px(px(24.0))
        .pt(px(18.0))
        .pb(px(12.0))
        .bg(theme.canvas_bg)
        .child(
            view()
                .w_full()
                .max_w(px(900.0))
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
                        .child(brand_mark_slot(&detail.id, false, 44.0, 24.0, theme))
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex_col()
                                .gap(px(3.0))
                                .child(
                                    text(detail.label.clone())
                                        .text_size(px(17.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.fg)
                                        .truncate(),
                                )
                                .child(
                                    text(subtitle)
                                        .text_size(px(12.0))
                                        .text_color(theme.fg_muted)
                                        .truncate(),
                                ),
                        ),
                )
                .child(status_badge(detail.status_label.clone(), badge_color)),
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

fn wrap_detail_scroll(content: View) -> AnyElement {
    scroll()
        .size_full()
        .min_h(px(0.0))
        .child(view().w_full().p(px(24.0)).child(content))
        .into_element()
}

fn wrap_detail_with_sticky_hero(hero: AnyElement, content: View) -> AnyElement {
    view()
        .size_full()
        .min_h(px(0.0))
        .flex_col()
        .child(hero)
        .child(
            scroll().flex_1().min_h(px(0.0)).w_full().child(
                view()
                    .w_full()
                    .px(px(24.0))
                    .pt(px(6.0))
                    .pb(px(28.0))
                    .child(content),
            ),
        )
        .into_element()
}
