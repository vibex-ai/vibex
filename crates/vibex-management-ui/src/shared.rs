//! Shared precision workbench widgets for Config Center resources (MCP, Skills,
//! Prompts): leading mark slots, agent logo clusters, agent enablement matrix
//! cards, sidebar rows, skeletons, validation banners, installed capsules, and
//! centered native import views.

use std::collections::BTreeMap;
use std::sync::Arc;

use nsh_base::button;
use nsh_core::{element::ImageSrc, prelude::*};
use vibex_core::{ResourceAgentMatrixSourceKind, ResourceDiscoveryStatus};
use vibex_nsh_ui::{
    NshLocale, NshTheme, agent_capsule, breadcrumb_header, callout_banner, centered_stage,
    empty_state, ghost_btn, icons, muted_pill, primary_btn, secondary_btn, section_card,
    skeleton_bar, status_badge, tonal_tile, tonal_tooltip, with_alpha,
};

use crate::{bridge::AgentTargetInfo, i18n};

/// Centered single-canvas stage width for Agents, MCP & Skills workbench grids.
pub const WORKBENCH_STAGE_MAX_WIDTH: f32 = 1120.0;

/// Centered detail & routing stage width for Providers & Gateway.
pub const PROVIDERS_STAGE_MAX_WIDTH: f32 = 1160.0;

/// Centered reading-width stage for detail, editor, import, and install review pages.
pub const DETAIL_STAGE_MAX_WIDTH: f32 = 920.0;

/// Centered editorial reading/writing canvas width for Prompts.
pub const PROMPT_WRITING_STAGE_MAX_WIDTH: f32 = 880.0;

/// Horizontal breathing room inside centered stages.
pub const STAGE_HORIZONTAL_PADDING: f32 = 28.0;

/// Full-height centered workbench stage (`flex_1`, `min_h(0)`) for split views
/// whose inner editor or list fills the remaining viewport height.
pub fn centered_full_height_stage(
    max_width_px: f32,
    horizontal_padding_px: f32,
    child: impl IntoElement,
) -> View {
    view()
        .w_full()
        .flex_1()
        .min_h(px(0.0))
        .min_w(px(0.0))
        .flex_row()
        .items_stretch()
        .justify_center()
        .child(
            view()
                .w_full()
                .max_w(px(max_width_px))
                .h_full()
                .min_h(px(0.0))
                .min_w(px(0.0))
                .px(px(horizontal_padding_px))
                .flex_col()
                .child(child),
        )
}

/// Fixed-size Tier 2 leading mark slot (`box_px × box_px`) with crisp 1px
/// inner hairline. Renders a runtime-fetched data-URI image when available,
/// falling back cleanly to a crisp monochrome SVG glyph.
pub fn resource_mark_slot(
    icon_data_uri: Option<&str>,
    fallback_icon: ImageSrc,
    box_px: f32,
    theme: NshTheme,
) -> View {
    let radius = (box_px * 0.28).clamp(6.0, 10.0);
    let inner_px = (box_px * 0.72).clamp(16.0, 32.0);
    let glyph_px = (box_px * 0.5).clamp(14.0, 22.0);

    let mut slot = view()
        .size(px(box_px))
        .rounded(px(radius))
        .bg(theme.tile_surface)
        .border_1()
        .border_color(theme.tile_border)
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .justify_center()
        .overflow_hidden();

    if let Some(uri) = icon_data_uri.filter(|s| !s.is_empty()) {
        slot = slot.child(
            image(ImageSrc::from(uri.to_string()))
                .size(px(inner_px))
                .rounded(px((radius - 2.0).max(4.0))),
        );
    } else {
        slot = slot.child(
            svg(fallback_icon)
                .size(px(glyph_px))
                .text_color(theme.fg_secondary),
        );
    }
    slot
}

/// Soft semantic green `✓ Installed` capsule button for catalog cards.
pub fn installed_capsule_btn(
    label: impl Into<String>,
    height_px: f32,
    theme: NshTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let bg = with_alpha(theme.success, if theme.dark { 0.14 } else { 0.10 });
    let hover_bg = with_alpha(theme.success, if theme.dark { 0.22 } else { 0.16 });
    let border = with_alpha(theme.success, if theme.dark { 0.34 } else { 0.28 });
    let hover_border = with_alpha(theme.success, if theme.dark { 0.48 } else { 0.42 });

    button()
        .on_press(on_press)
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(4.0))
        .h(px(height_px))
        .px(px(9.0))
        .rounded_full()
        .flex_shrink_0()
        .bg(bg)
        .border_1()
        .border_color(border)
        .transition_colors()
        .duration(120.0)
        .ease_out()
        .hover(move |s| s.bg(hover_bg).border_color(hover_border))
        .child(
            svg(icons::check())
                .size(px(11.5))
                .flex_shrink_0()
                .text_color(theme.success),
        )
        .child(
            text(label.into())
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.success)
                .truncate(),
        )
        .into_element()
}

/// Compact row of enabled Agent brand marks shown on MCP / Skills sidebar items.
pub fn agent_logo_cluster(
    enabled_agent_ids: &[String],
    agents: &[AgentTargetInfo],
    theme: NshTheme,
) -> AnyElement {
    if enabled_agent_ids.is_empty() {
        return view().size(px(0.0)).into_element();
    }

    let max_visible = 5usize;
    let mut row = view()
        .flex_row()
        .items_center()
        .flex_wrap()
        .gap(px(4.0))
        .pt(px(2.0));

    let agent_map: BTreeMap<&str, &AgentTargetInfo> =
        agents.iter().map(|a| (a.id.as_str(), a)).collect();

    for id in enabled_agent_ids.iter().take(max_visible) {
        let identity = agent_map
            .get(id.as_str())
            .map(|a| a.brand_identity.as_str())
            .unwrap_or(id.as_str());
        let label = agent_map
            .get(id.as_str())
            .map(|a| a.display_name.as_str())
            .unwrap_or(id.as_str());
        let logo = icons::agent_brand_logo(identity, false, 12.0, theme.fg, theme.fg_muted);
        row = row.child(
            view()
                .size(px(18.0))
                .rounded(px(5.0))
                .bg(theme.segmented_track(true))
                .flex_row()
                .items_center()
                .justify_center()
                .tooltip(tonal_tooltip(label, theme))
                .child(logo),
        );
    }

    if enabled_agent_ids.len() > max_visible {
        let extra = enabled_agent_ids.len() - max_visible;
        row = row.child(
            view()
                .h(px(18.0))
                .px(px(5.0))
                .rounded(px(5.0))
                .bg(theme.segmented_track(true))
                .flex_row()
                .items_center()
                .justify_center()
                .child(
                    text(format!("+{extra}"))
                        .text_size(px(10.0))
                        .font_weight(FontWeight::MEDIUM)
                        .tabular_nums()
                        .text_color(theme.fg_muted),
                ),
        );
    }

    row.into_element()
}

/// Precision hairline sidebar card row for Prompts and resource lists.
#[allow(clippy::too_many_arguments)]
pub fn resource_sidebar_row(
    title: String,
    subtitle: String,
    icon_uri: Option<&str>,
    fallback_icon: ImageSrc,
    enabled: bool,
    selected: bool,
    enabled_agent_ids: &[String],
    agents: &[AgentTargetInfo],
    theme: NshTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let base_bg = if selected {
        with_alpha(theme.primary, if theme.dark { 0.18 } else { 0.11 })
    } else {
        theme.card_surface
    };
    let hover_bg = if selected {
        with_alpha(theme.primary, if theme.dark { 0.24 } else { 0.16 })
    } else {
        theme.card_hover_bg
    };
    let base_border = if selected {
        with_alpha(theme.primary, if theme.dark { 0.46 } else { 0.36 })
    } else {
        theme.card_border
    };
    let hover_border = if selected {
        with_alpha(theme.primary, if theme.dark { 0.60 } else { 0.48 })
    } else {
        theme.card_hover_border
    };
    let dot_color = if enabled {
        theme.success
    } else {
        theme.fg_muted
    };

    let mut text_col = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_col()
        .gap(px(3.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    text(title)
                        .text_size(px(12.5))
                        .font_weight(if selected {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(if selected { theme.primary } else { theme.fg })
                        .truncate(),
                )
                .child(
                    view()
                        .size(px(7.0))
                        .rounded_full()
                        .flex_shrink_0()
                        .bg(dot_color),
                ),
        )
        .child(
            text(subtitle)
                .text_size(px(11.0))
                .text_color(theme.fg_muted)
                .truncate(),
        );

    if !enabled_agent_ids.is_empty() {
        text_col = text_col.child(agent_logo_cluster(enabled_agent_ids, agents, theme));
    }

    button()
        .on_press(on_press)
        .w_full()
        .p(px(10.0))
        .rounded(px(10.0))
        .bg(base_bg)
        .border_1()
        .border_color(base_border)
        .flex_row()
        .items_start()
        .gap(px(10.0))
        .transition_colors()
        .duration(110.0)
        .ease_out()
        .hover(move |s| s.bg(hover_bg).border_color(hover_border))
        .child(resource_mark_slot(icon_uri, fallback_icon, 36.0, theme))
        .child(text_col)
        .into_element()
}

/// Full-width tonal action button used to open the MCP / Skill Market from the
/// resource sidebar.
pub fn market_entry_button(
    label: &'static str,
    active: bool,
    theme: NshTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let bg = if active {
        with_alpha(theme.primary, if theme.dark { 0.24 } else { 0.14 })
    } else {
        theme.nested_tile_bg()
    };
    let hover = if active {
        with_alpha(theme.primary, if theme.dark { 0.30 } else { 0.19 })
    } else {
        theme.surface_hover
    };
    let fg = if active { theme.primary } else { theme.fg };

    button()
        .on_press(on_press)
        .w_full()
        .h(px(34.0))
        .px(px(12.0))
        .rounded(px(9.0))
        .bg(bg)
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .transition_colors()
        .duration(120.0)
        .ease_out()
        .hover(move |s| s.bg(hover))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .min_w(px(0.0))
                .child(svg(icons::package()).size(px(14.0)).text_color(fg))
                .child(
                    text(label)
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(fg)
                        .truncate(),
                ),
        )
        .child(
            svg(icons::chevron_right())
                .size(px(13.0))
                .flex_shrink_0()
                .text_color(if active {
                    theme.primary
                } else {
                    theme.fg_muted
                }),
        )
        .into_element()
}

/// Equal-height tonal skeleton placeholders shown while a resource list loads.
pub fn resource_sidebar_skeleton(count: usize, theme: NshTheme) -> AnyElement {
    let mut col = view().w_full().flex_col().gap(px(6.0));
    for _ in 0..count {
        col = col.child(
            tonal_tile(theme)
                .p(px(10.0))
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
                        .child(skeleton_bar(Some(120.0), 12.0, theme))
                        .child(skeleton_bar(Some(84.0), 10.0, theme)),
                ),
        );
    }
    col.into_element()
}

/// Semantic validation result banner shown on MCP / Skill detail pages.
pub fn validation_result_banner(
    message: &str,
    failed: bool,
    locale: NshLocale,
    theme: NshTheme,
) -> AnyElement {
    let tone = if failed { theme.danger } else { theme.success };
    let icon = if failed {
        icons::alert_triangle()
    } else {
        icons::check_circle()
    };
    let prefix = if failed {
        locale.tr("Validation failed", "验证未通过", "驗證未通過")
    } else {
        locale.tr("Validation passed", "验证通过", "驗證通過")
    };
    callout_banner(icon, format!("{prefix}: {message}"), tone, None, theme)
}

/// Entry descriptor for one Agent in an enablement matrix card.
#[derive(Clone, Debug)]
pub struct MatrixAgentRow {
    pub agent_id: String,
    pub display_name: String,
    pub brand_identity: String,
    pub enabled: bool,
    pub source_kind: Option<ResourceAgentMatrixSourceKind>,
}

/// Borderless Agent Enablement Matrix card with `Enable all` / `Disable all`
/// bulk actions and wrapping high-contrast `agent_capsule` toggles.
#[allow(clippy::too_many_arguments)]
pub fn agent_enablement_matrix_card(
    rows: Vec<MatrixAgentRow>,
    disabled: bool,
    locale: NshLocale,
    theme: NshTheme,
    on_toggle_agent: impl Fn(String, bool) + 'static,
    on_toggle_all: impl Fn(bool) + 'static,
) -> AnyElement {
    let on_toggle_agent = Arc::new(on_toggle_agent);
    let on_toggle_all = Arc::new(on_toggle_all);
    let all_enabled = !rows.is_empty() && rows.iter().all(|r| r.enabled);
    let any_enabled = rows.iter().any(|r| r.enabled);

    let on_enable_all = on_toggle_all.clone();
    let on_disable_all = on_toggle_all;

    let actions = view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(ghost_btn(
            locale.tr("Enable all", "全部启用", "全部啟用"),
            None,
            false,
            disabled || all_enabled || rows.is_empty(),
            26.0,
            theme,
            move || on_enable_all(true),
        ))
        .child(ghost_btn(
            locale.tr("Disable all", "全部停用", "全部停用"),
            None,
            false,
            disabled || !any_enabled,
            26.0,
            theme,
            move || on_disable_all(false),
        ))
        .into_element();

    let body = if rows.is_empty() {
        view()
            .p(px(10.0))
            .child(
                text(locale.tr(
                    "No agents added yet. Add an agent in the Agents section first.",
                    "尚未添加任何 Agent，请先在 Agents 分区中添加。",
                    "尚未新增任何 Agent，請先在 Agents 分區中新增。",
                ))
                .text_size(px(12.0))
                .text_color(theme.fg_muted),
            )
            .into_element()
    } else {
        let mut grid = view()
            .w_full()
            .p(px(8.0))
            .flex_row()
            .flex_wrap()
            .gap(px(8.0));
        for row in rows {
            let cb = on_toggle_agent.clone();
            let id = row.agent_id.clone();
            let next = !row.enabled;
            let source_hint = row.source_kind.map(|src| {
                format!(
                    "{} · {}",
                    if row.enabled {
                        locale.tr("Enabled", "已启用", "已啟用")
                    } else {
                        locale.tr("Disabled", "已停用", "已停用")
                    },
                    i18n::matrix_source_label(src, locale)
                )
            });

            let capsule = agent_capsule(
                &row.brand_identity,
                row.display_name,
                row.enabled,
                disabled,
                None,
                theme,
                move || cb(id.clone(), next),
                None,
            );
            let wrapped = if let Some(tip) = source_hint {
                view()
                    .tooltip(tonal_tooltip(tip, theme))
                    .child(capsule)
                    .into_element()
            } else {
                capsule
            };
            grid = grid.child(wrapped);
        }
        grid.into_element()
    };

    section_card(
        Some(locale.tr("Agent enablement", "Agent 启用范围", "Agent 啟用範圍")),
        Some(locale.tr(
            "Choose which added agents can access this resource.",
            "选择哪些已添加的 Agent 可以使用该资源。",
            "選擇哪些已新增的 Agent 可以使用該資源。",
        )),
        Some(actions),
        vec![body],
        theme,
    )
    .into_element()
}

/// Normalized candidate row for the shared Native Import view (MCP or Skills).
#[derive(Clone, Debug)]
pub struct ImportCandidateRow {
    pub discovery_id: String,
    pub display_name: String,
    pub source_agent: String,
    pub source_path: String,
    pub status: ResourceDiscoveryStatus,
    pub detail: Option<String>,
    pub can_import: bool,
}

/// Shared centered Native Import workbench for discovering and importing
/// locally configured MCP servers or Skills from installed Agents.
#[allow(clippy::too_many_arguments)]
pub fn native_import_view(
    section_label: &'static str,
    title: &'static str,
    subtitle: &'static str,
    discovering: bool,
    busy_import: bool,
    rows: Vec<ImportCandidateRow>,
    locale: NshLocale,
    theme: NshTheme,
    on_back: impl Fn() + 'static,
    on_detect: impl Fn() + 'static,
    on_import: impl Fn(String) + 'static,
) -> AnyElement {
    let on_import = Arc::new(on_import);
    let on_back = Arc::new(on_back);

    let header = view()
        .w_full()
        .flex_shrink_0()
        .pt(px(20.0))
        .pb(px(14.0))
        .child(centered_stage(
            DETAIL_STAGE_MAX_WIDTH,
            STAGE_HORIZONTAL_PADDING,
            view()
                .w_full()
                .flex_col()
                .gap(px(8.0))
                .child(breadcrumb_header(
                    vec![format!("← {section_label}"), title.to_string()],
                    None,
                    theme,
                    move |idx| {
                        if idx == 0 {
                            on_back();
                        }
                    },
                ))
                .child(
                    text(subtitle)
                        .text_size(px(12.0))
                        .text_color(theme.fg_muted),
                ),
        ));

    let body_content: AnyElement = if discovering {
        view()
            .w_full()
            .py(px(8.0))
            .flex_col()
            .gap(px(10.0))
            .child(resource_sidebar_skeleton(4, theme))
            .into_element()
    } else if rows.is_empty() {
        view()
            .w_full()
            .py(px(12.0))
            .child(empty_state(
                icons::download(),
                locale.tr("No import candidates", "未发现可导入项", "未發現可匯入項"),
                Some(
                    locale
                        .tr(
                            "Scan local agent configs again after installing or configuring items in external agents.",
                            "在本地 Agent 中新增配置后，可点击下方按钮重新检测。",
                            "在本地 Agent 中新增設定後，可點擊下方按鈕重新偵測。",
                        )
                        .to_string(),
                ),
                None,
                theme,
            ))
            .into_element()
    } else {
        let mut list = view().w_full().pb(px(20.0)).flex_col().gap(px(10.0));

        for row in rows {
            let tone = match row.status {
                ResourceDiscoveryStatus::Importable => theme.success,
                ResourceDiscoveryStatus::AlreadyImported => theme.info,
                ResourceDiscoveryStatus::Unsupported => theme.warning,
                ResourceDiscoveryStatus::Error => theme.danger,
            };
            let cb = on_import.clone();
            let discovery_id = row.discovery_id.clone();

            let mut info = view()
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
                            text(row.display_name)
                                .text_size(px(13.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg)
                                .truncate(),
                        )
                        .child(muted_pill(row.source_agent, false, theme))
                        .child(status_badge(
                            i18n::discovery_status_label(row.status, locale),
                            tone,
                        )),
                )
                .child(
                    text(row.source_path)
                        .text_size(px(11.0))
                        .font_family(SharedString::from("monospace"))
                        .text_color(theme.fg_muted)
                        .truncate(),
                );

            if let Some(detail) = row.detail.filter(|s| !s.trim().is_empty()) {
                info = info.child(
                    text(detail)
                        .text_size(px(11.5))
                        .text_color(theme.fg_secondary),
                );
            }

            let action_btn = if row.can_import {
                primary_btn(
                    locale.tr("Import", "导入", "匯入"),
                    None,
                    busy_import,
                    28.0,
                    theme,
                    move || cb(discovery_id.clone()),
                )
            } else {
                secondary_btn(
                    locale.tr("Import", "导入", "匯入"),
                    None,
                    true,
                    true,
                    28.0,
                    theme,
                    || {},
                )
            };

            list = list.child(
                view()
                    .w_full()
                    .p(px(14.0))
                    .rounded(px(12.0))
                    .bg(theme.card_surface)
                    .border_1()
                    .border_color(theme.card_border)
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(info)
                    .child(action_btn),
            );
        }

        list.into_element()
    };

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
                .justify_between()
                .gap(px(12.0))
                .child(
                    text(locale.tr(
                        "Scans installed local agents for native configurations.",
                        "扫描本机已安装 Agent 的原生配置文件。",
                        "掃描本機已安裝 Agent 的原生設定檔。",
                    ))
                    .text_size(px(11.5))
                    .text_color(theme.fg_muted)
                    .truncate(),
                )
                .child(secondary_btn(
                    if discovering {
                        locale.tr("Detecting", "检测中", "偵測中")
                    } else {
                        locale.tr("Detect", "重新检测", "重新偵測")
                    },
                    Some(icons::refresh()),
                    discovering,
                    true,
                    30.0,
                    theme,
                    on_detect,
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
                    body_content,
                )),
        )
        .child(footer)
        .into_element()
}
