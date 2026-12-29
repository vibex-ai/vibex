//! Sticky-breadcrumb 5-Tab Plugin Detail Workbench (`Overview`, `Settings`,
//! `Permissions`, `Versions`, `Diagnostics`).

use std::collections::BTreeMap;
use std::sync::Arc;

use nsh_core::{element::ImageSrc, prelude::*};
use serde_json::Value;
use vibex_core::{
    InstalledPlugin, PluginAutoUpdatePolicy, PluginDetailResponse, PluginLifecycleState,
    PluginManifest, PluginMarketDetail, PluginResolvedScreenshot, PluginTrustTier,
};
use vibex_nsh_ui::{
    NshLocale, NshTheme, UnderlineTabItem, accent_cta_btn, callout_banner, centered_stage,
    empty_state, format_compact_number, ghost_btn, icon_btn, icons, kv_row,
    markdown_view_with_image_press, muted_pill, secondary_btn, secret_field, section_card,
    setting_row, skeleton_bar, status_badge, status_pill, text_field, toggle_switch, tonal_tile,
    tonal_tooltip, workbench_breadcrumb_bar, workbench_underline_tabs,
};

use crate::{
    bridge::{
        ManagementBridge, ManagementCommand, ManagementSnapshot, PluginDetailTab,
        PluginPermissionRiskTier, PluginRuntimeDiagnosticsView, classify_plugin_permission_tier,
    },
    i18n,
    plugins::PluginsLocalState,
    shared::{
        DETAIL_STAGE_MAX_WIDTH, DetailSpecItem, MatrixAgentRow, STAGE_HORIZONTAL_PADDING,
        agent_enablement_matrix_card, detail_identity_plate_with_extras, resource_mark_slot,
    },
};

pub fn render_plugin_detail_workbench(
    snap: &ManagementSnapshot,
    local: PluginsLocalState,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let plugins = &snap.plugins;
    let installed_detail = plugins.installed_detail.as_ref();
    let market_detail = plugins.market_detail.as_ref();

    let display_name = installed_detail
        .map(|d| {
            super::localized_plugin_text(
                &d.plugin.display_name,
                &d.plugin.manifest.name_locales,
                locale,
            )
            .to_owned()
        })
        .or_else(|| {
            market_detail.map(|m| {
                super::localized_plugin_text(&m.entry.name, &m.entry.name_locales, locale)
                    .to_owned()
            })
        })
        .or_else(|| plugins.selected_detail_id.clone())
        .unwrap_or_else(|| i18n::plugins_section_title(locale).to_string());

    let b_back = bridge.clone();
    let breadcrumb = workbench_breadcrumb_bar(
        i18n::plugins_section_title(locale),
        display_name,
        installed_detail.map(|d| {
            status_pill(
                i18n::plugin_lifecycle_label(d.plugin.lifecycle_state, locale),
                lifecycle_color(d.plugin.lifecycle_state, theme),
                true,
                theme,
            )
            .into_element()
        }),
        Vec::new(),
        DETAIL_STAGE_MAX_WIDTH,
        STAGE_HORIZONTAL_PADDING,
        theme,
        move || b_back.send(ManagementCommand::ClosePluginDetail),
    );

    if plugins.detail_loading && installed_detail.is_none() && market_detail.is_none() {
        let skel = view()
            .w_full()
            .flex_col()
            .gap(px(14.0))
            .child(skeleton_bar(Some(240.0), 22.0, theme))
            .child(skeleton_bar(Some(420.0), 14.0, theme))
            .child(skeleton_bar(Some(560.0), 96.0, theme));
        return view()
            .size_full()
            .flex_col()
            .child(breadcrumb)
            .child(scroll().flex_1().w_full().child(centered_stage(
                DETAIL_STAGE_MAX_WIDTH,
                STAGE_HORIZONTAL_PADDING,
                skel.py(px(20.0)),
            )))
            .into_element();
    }

    let manifest = installed_detail
        .map(|d| &d.plugin.manifest)
        .or_else(|| market_detail.map(|m| &m.manifest));

    let Some(manifest) = manifest else {
        return view()
            .size_full()
            .flex_col()
            .child(breadcrumb)
            .child(centered_stage(
                DETAIL_STAGE_MAX_WIDTH,
                STAGE_HORIZONTAL_PADDING,
                empty_state(
                    icons::extension_puzzle(),
                    locale.tr(
                        "Plugin details unavailable",
                        "无法加载插件详情",
                        "無法載入外掛詳情",
                    ),
                    plugins.error.clone(),
                    None,
                    theme,
                ),
            ))
            .into_element();
    };

    let identity = render_identity_plate(
        snap,
        manifest,
        installed_detail,
        market_detail,
        local,
        locale,
        theme,
        bridge.clone(),
    );

    // Dynamic 5-tab bar: show only tabs relevant to installed/marketplace state.
    let mut tabs: Vec<(PluginDetailTab, UnderlineTabItem)> = vec![(
        PluginDetailTab::Overview,
        UnderlineTabItem::new(locale.tr("Overview", "概览", "概覽")),
    )];
    if installed_detail.is_some() {
        tabs.push((
            PluginDetailTab::Settings,
            UnderlineTabItem::new(locale.tr("Settings", "配置", "設定")),
        ));
    }
    tabs.push((
        PluginDetailTab::Permissions,
        UnderlineTabItem::new(locale.tr("Permissions", "权限", "權限")),
    ));
    let has_versions = market_detail.is_some_and(|m| !m.versions.is_empty())
        || installed_detail.is_some_and(|d| !d.versions.is_empty());
    if has_versions {
        tabs.push((
            PluginDetailTab::Versions,
            UnderlineTabItem::new(locale.tr("Versions", "版本", "版本")),
        ));
    }
    if installed_detail.is_some() {
        tabs.push((
            PluginDetailTab::Diagnostics,
            UnderlineTabItem::new(locale.tr("Diagnostics", "诊断", "診斷")),
        ));
    }

    let active_tab = local.detail_tab.get();
    let active_idx = tabs
        .iter()
        .position(|(tab, _)| *tab == active_tab)
        .unwrap_or(0);
    let resolved_tab = tabs[active_idx].0;
    let tab_keys: Vec<PluginDetailTab> = tabs.iter().map(|(tab, _)| *tab).collect();
    let tab_items: Vec<UnderlineTabItem> = tabs.into_iter().map(|(_, item)| item).collect();
    let tab_bar = workbench_underline_tabs(tab_items, active_idx, theme, move |idx| {
        if let Some(&next) = tab_keys.get(idx) {
            local.detail_tab.set(next);
        }
    });

    let tab_body = match resolved_tab {
        PluginDetailTab::Overview => render_overview_tab(
            plugins,
            manifest,
            installed_detail,
            market_detail,
            local,
            locale,
            theme,
            bridge,
        ),
        PluginDetailTab::Settings => render_settings_tab(
            snap,
            installed_detail.expect("settings tab requires installed detail"),
            plugins.is_local_authority,
            local,
            locale,
            theme,
            bridge,
        ),
        PluginDetailTab::Permissions => {
            render_permissions_tab(plugins, manifest, installed_detail, locale, theme, bridge)
        }
        PluginDetailTab::Versions => render_versions_tab(
            plugins,
            installed_detail,
            market_detail,
            locale,
            theme,
            bridge,
        ),
        PluginDetailTab::Diagnostics => render_diagnostics_tab(
            plugins,
            installed_detail.expect("diagnostics tab requires installed detail"),
            plugins.runtime_diagnostics.as_ref(),
            locale,
            theme,
            bridge,
        ),
    };

    let mut stage_col = view()
        .w_full()
        .pt(px(20.0))
        .pb(px(56.0))
        .flex_col()
        .gap(px(18.0));
    if let Some(busy_msg) = plugins.busy_message.as_deref() {
        stage_col = stage_col.child(super::render_busy_progress_banner(busy_msg, theme));
    }
    stage_col = stage_col
        .child(identity)
        .child(
            view()
                .w_full()
                .border_b_1()
                .border_b_color(theme.divider_border)
                .child(tab_bar),
        )
        .child(tab_body);

    view()
        .size_full()
        .flex_col()
        .min_h(px(0.0))
        .child(breadcrumb)
        .child(
            scroll()
                .flex_1()
                .w_full()
                .min_h(px(0.0))
                .child(centered_stage(
                    DETAIL_STAGE_MAX_WIDTH,
                    STAGE_HORIZONTAL_PADDING,
                    stage_col,
                )),
        )
        .into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_identity_plate(
    snap: &ManagementSnapshot,
    manifest: &PluginManifest,
    installed_detail: Option<&PluginDetailResponse>,
    market_detail: Option<&PluginMarketDetail>,
    local: PluginsLocalState,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let plugin_id_str = manifest.id.as_str().to_string();
    let icon_uri = super::resolve_plugin_icon_uri(snap, manifest.id.as_str());
    let fallback_icon = if !manifest.contributes.themes.is_empty() {
        icons::palette()
    } else {
        icons::extension_puzzle()
    };
    let icon_tile = resource_mark_slot(icon_uri, fallback_icon, 48.0, theme).into_element();

    let trust_tier = installed_detail
        .map(|d| d.plugin.trust_tier)
        .or_else(|| market_detail.map(|m| m.entry.trust_tier))
        .unwrap_or(PluginTrustTier::Community);
    let trust_color = match trust_tier {
        PluginTrustTier::Official => theme.info,
        PluginTrustTier::Verified => theme.success,
        PluginTrustTier::Community => theme.fg_muted,
        PluginTrustTier::LocalDev => theme.warning,
    };

    let update_cand = snap
        .plugins
        .update_candidates
        .iter()
        .find(|u| u.plugin_id == manifest.id);

    let any_busy = snap.plugins.busy_action.is_some();
    let this_trying = super::is_plugin_action_busy(&snap.plugins, &plugin_id_str, "try");
    let this_inspecting = super::is_plugin_action_busy(&snap.plugins, &plugin_id_str, "inspect");
    let this_installing = super::is_plugin_action_busy(&snap.plugins, &plugin_id_str, "install")
        || super::is_plugin_action_busy(&snap.plugins, &plugin_id_str, "install_apply");
    let this_updating = super::is_plugin_action_busy(&snap.plugins, &plugin_id_str, "update");
    let this_reloading = super::is_plugin_action_busy(&snap.plugins, &plugin_id_str, "reload");
    let this_pinning = super::is_plugin_action_busy(&snap.plugins, &plugin_id_str, "pin");
    let this_uninstalling =
        super::is_plugin_action_busy(&snap.plugins, &plugin_id_str, "uninstall");

    let is_fav = snap.plugins.favorite_plugin_ids.contains(&plugin_id_str);
    let pid_fav = plugin_id_str.clone();
    let b_fav = bridge.clone();
    let mut header_actions: Vec<AnyElement> = vec![
        view()
            .tooltip(tonal_tooltip(
                if is_fav {
                    locale.tr("Remove from favorites", "取消收藏", "取消收藏")
                } else {
                    locale.tr("Favorite", "收藏", "收藏")
                },
                theme,
            ))
            .child(icon_btn(
                if is_fav {
                    icons::star_filled()
                } else {
                    icons::star()
                },
                30.0,
                14.0,
                if is_fav {
                    theme.warning
                } else {
                    theme.fg_muted
                },
                false,
                theme,
                move || {
                    b_fav.send(ManagementCommand::TogglePluginFavorite {
                        plugin_id: pid_fav.clone(),
                    });
                },
            ))
            .into_element(),
    ];
    if let Some(inst) = installed_detail.map(|d| &d.plugin) {
        if let Some(cand) = update_cand {
            let pid = plugin_id_str.clone();
            let b = bridge.clone();
            header_actions.push(super::loading_accent_cta_btn(
                locale.tr_fmt(
                    "Review & update to v{v}",
                    "审核并更新至 v{v}",
                    "審核並更新至 v{v}",
                    &[("v", cand.target_version.clone())],
                ),
                locale.tr("Updating...", "更新中...", "更新中..."),
                Some(icons::refresh()),
                this_updating,
                any_busy,
                30.0,
                theme,
                move || {
                    b.send(ManagementCommand::OpenPluginUpdateReview {
                        plugin_id: pid.clone(),
                    })
                },
            ));
        } else if !manifest.contributes.themes.is_empty() {
            let pid = plugin_id_str.clone();
            let slug = manifest.slug.clone();
            let b = bridge.clone();
            header_actions.push(super::loading_secondary_btn(
                locale.tr("Try theme", "试穿主题", "試套主題"),
                locale.tr("Loading preview...", "试穿加载中...", "載入預覽中..."),
                Some(icons::palette()),
                this_trying,
                any_busy,
                false,
                30.0,
                theme,
                move || {
                    b.send(ManagementCommand::TryPluginTheme {
                        plugin_id: pid.clone(),
                        theme_slug: slug.clone(),
                    })
                },
            ));
            let pid_apply = plugin_id_str.clone();
            let b_apply = bridge.clone();
            header_actions.push(accent_cta_btn(
                locale.tr("Apply theme", "应用主题", "套用主題"),
                Some(icons::check()),
                any_busy,
                30.0,
                theme,
                move || {
                    b_apply.send(ManagementCommand::ApplyPluginTheme {
                        plugin_id: pid_apply.clone(),
                    })
                },
            ));
        }
        let is_local_dev = matches!(
            inst.source_kind,
            vibex_core::PluginSourceKind::LocalDirectory | vibex_core::PluginSourceKind::AiAuthored
        );
        if is_local_dev
            && snap.plugins.is_local_authority
            && let Some(dir) = inst.source_uri.clone().filter(|d| !d.trim().is_empty())
        {
            let dir_reveal = dir.clone();
            let b_reveal = bridge.clone();
            header_actions.push(secondary_btn(
                locale.tr("Reveal folder", "打开目录", "開啟資料夾"),
                Some(icons::folder()),
                any_busy,
                false,
                30.0,
                theme,
                move || {
                    b_reveal.send(ManagementCommand::RevealLocalPluginFolder {
                        directory: dir_reveal.clone(),
                    });
                },
            ));
            let pid_reload = plugin_id_str.clone();
            let b_reload = bridge.clone();
            header_actions.push(super::loading_secondary_btn(
                locale.tr("Reload now", "立即重载", "立即重載"),
                locale.tr("Reloading...", "重载中...", "重載中..."),
                Some(icons::refresh()),
                this_reloading,
                any_busy,
                false,
                30.0,
                theme,
                move || {
                    b_reload.send(ManagementCommand::ReloadLocalPlugin {
                        plugin_id: pid_reload.clone(),
                        directory: dir.clone(),
                    });
                },
            ));
        }
        let pid_pin = plugin_id_str.clone();
        let next_pin = if inst.pinned_version.is_some() {
            None
        } else {
            Some(inst.installed_version.clone())
        };
        let b_pin = bridge.clone();
        header_actions.push(super::loading_secondary_btn(
            if inst.pinned_version.is_some() {
                locale.tr("Resume updates", "恢复跟随更新", "恢復跟隨更新")
            } else {
                locale.tr("Pin version", "锁定当前版本", "鎖定目前版本")
            },
            locale.tr("Updating...", "更新中...", "更新中..."),
            None,
            this_pinning,
            any_busy,
            false,
            30.0,
            theme,
            move || {
                b_pin.send(ManagementCommand::PinPluginVersion {
                    plugin_id: pid_pin.clone(),
                    pinned_version: next_pin.clone(),
                })
            },
        ));
        let pid_del = plugin_id_str.clone();
        let name_del = inst.display_name.clone();
        header_actions.push(super::loading_danger_btn(
            locale.tr("Uninstall plugin", "卸载插件", "解除安裝外掛"),
            locale.tr("Uninstalling...", "卸载中...", "解除安裝中..."),
            Some(icons::trash()),
            false,
            this_uninstalling,
            any_busy,
            30.0,
            theme,
            move || {
                local
                    .uninstall_confirm
                    .set(Some((pid_del.clone(), name_del.clone())))
            },
        ));
    } else {
        if !manifest.contributes.themes.is_empty() {
            let pid = plugin_id_str.clone();
            let slug = manifest.slug.clone();
            let b = bridge.clone();
            header_actions.push(super::loading_secondary_btn(
                locale.tr("Try theme", "试穿主题", "試套主題"),
                locale.tr("Loading preview...", "试穿加载中...", "載入預覽中..."),
                Some(icons::palette()),
                this_trying,
                any_busy,
                false,
                30.0,
                theme,
                move || {
                    b.send(ManagementCommand::TryPluginTheme {
                        plugin_id: pid.clone(),
                        theme_slug: slug.clone(),
                    })
                },
            ));
        }
        let pid = plugin_id_str;
        header_actions.push(super::loading_accent_cta_btn(
            locale.tr("Install plugin", "安装插件", "安裝外掛"),
            if this_inspecting {
                locale.tr("Checking...", "检查中...", "檢查中...")
            } else {
                locale.tr("Installing...", "安装中...", "安裝中...")
            },
            Some(icons::download()),
            this_inspecting || this_installing,
            any_busy,
            30.0,
            theme,
            move || {
                bridge.send(ManagementCommand::RequestPluginInstall {
                    plugin_id: Some(pid.clone()),
                    version: None,
                    source_uri: None,
                    apply_theme: false,
                })
            },
        ));
    }

    let mut specs = vec![
        DetailSpecItem::text(
            locale.tr("Version", "版本", "版本"),
            format!("v{}", manifest.version),
            true,
            theme,
        ),
        DetailSpecItem::text(
            locale.tr("Publisher", "发布者", "發佈者"),
            format!("@{}", manifest.publisher),
            false,
            theme,
        ),
        DetailSpecItem::text(
            locale.tr("License", "许可证", "授權條款"),
            manifest.license.clone(),
            true,
            theme,
        ),
        DetailSpecItem::text(
            locale.tr("Requires Vibex", "最低 Vibex 版本", "最低 Vibex 版本"),
            format!(">= {}", manifest.min_vibex_version),
            true,
            theme,
        ),
    ];
    if let Some(m) = market_detail {
        specs.push(DetailSpecItem::text(
            locale.tr("Downloads", "下载量", "下載量"),
            format!("↓ {}", format_compact_number(m.entry.downloads)),
            false,
            theme,
        ));
    }

    detail_identity_plate_with_extras(
        icon_tile,
        super::localized_plugin_text(&manifest.name, &manifest.name_locales, locale).to_owned(),
        Some(
            status_badge(i18n::plugin_trust_label(trust_tier, locale), trust_color).into_element(),
        ),
        Some(manifest.id.as_str().to_string()),
        Some(
            super::localized_plugin_description(
                &manifest.description,
                &manifest.description_locales,
                locale,
            )
            .to_owned(),
        ),
        specs,
        header_actions,
        None,
        theme,
    )
}

#[allow(clippy::too_many_arguments)]
fn render_overview_tab(
    plugins: &crate::bridge::PluginsSlice,
    manifest: &PluginManifest,
    installed_detail: Option<&PluginDetailResponse>,
    market_detail: Option<&PluginMarketDetail>,
    local: PluginsLocalState,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let mut col = view().w_full().flex_col().gap(px(16.0));

    // Theme preview card when the plugin contributes themes.
    if !manifest.contributes.themes.is_empty() {
        let pid = manifest.id.as_str().to_string();
        let slug = manifest.slug.clone();
        let b_try = bridge.clone();
        let any_busy = plugins.busy_action.is_some();
        let this_trying = super::is_plugin_action_busy(plugins, &pid, "try");
        let mut theme_btns =
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(super::loading_secondary_btn(
                    locale.tr("Try theme", "试穿主题", "試套主題"),
                    locale.tr("Loading preview...", "试穿加载中...", "載入預覽中..."),
                    Some(icons::palette()),
                    this_trying,
                    any_busy,
                    true,
                    28.0,
                    theme,
                    move || {
                        b_try.send(ManagementCommand::TryPluginTheme {
                            plugin_id: pid.clone(),
                            theme_slug: slug.clone(),
                        })
                    },
                ));
        if installed_detail.is_some() {
            let pid_apply = manifest.id.as_str().to_string();
            let b_apply = bridge.clone();
            theme_btns = theme_btns.child(accent_cta_btn(
                locale.tr("Apply theme", "应用主题", "套用主題"),
                Some(icons::check()),
                any_busy,
                28.0,
                theme,
                move || {
                    b_apply.send(ManagementCommand::ApplyPluginTheme {
                        plugin_id: pid_apply.clone(),
                    })
                },
            ));
        }
        let resolved_swatch = market_detail
            .and_then(|d| d.entry.theme_swatch.as_ref())
            .or_else(|| {
                plugins
                    .market_entries
                    .iter()
                    .find(|e| e.plugin_id == manifest.id)
                    .and_then(|e| e.theme_swatch.as_ref())
            });
        let mut swatch_row_items: Vec<View> = Vec::new();
        if let Some(swatch) = resolved_swatch {
            if let Some(dark_bar) =
                super::render_theme_palette_swatch_stops(&swatch.dark, 18.0, theme)
            {
                swatch_row_items.push(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            text(locale.tr("Dark palette", "深色配色", "深色配色"))
                                .text_size(px(11.0))
                                .text_color(theme.fg_muted),
                        )
                        .child(dark_bar),
                );
            }
            if let Some(light_bar) =
                super::render_theme_palette_swatch_stops(&swatch.light, 18.0, theme)
            {
                swatch_row_items.push(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            text(locale.tr("Light palette", "浅色配色", "淺色配色"))
                                .text_size(px(11.0))
                                .text_color(theme.fg_muted),
                        )
                        .child(light_bar),
                );
            }
        }
        let mut theme_card_body = view().w_full().flex_col().gap(px(12.0)).child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    view()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            text(locale.tr(
                                "Zero-restart Theme Pack",
                                "零重启热插拔主题包",
                                "零重啟熱插拔主題包",
                            ))
                            .text_size(px(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg),
                        )
                        .child(
                            text(locale.tr(
                                "Validated against WCAG 4.5:1 foreground contrast floor. Try live before committing.",
                                "已通过 WCAG 4.5:1 文本对比度校验，支持安装前实时试穿。",
                                "已通過 WCAG 4.5:1 文字對比度驗證，支援安裝前即時試套。",
                            ))
                            .text_size(px(12.0))
                            .text_color(theme.fg_muted),
                        ),
                )
                .child(theme_btns),
        );
        if !swatch_row_items.is_empty() {
            let mut row = view().w_full().flex_row().gap(px(12.0));
            for item in swatch_row_items {
                row = row.child(item);
            }
            theme_card_body = theme_card_body.child(row);
        }
        col = col.child(tonal_tile(theme).p(px(14.0)).child(theme_card_body));
    }

    // Included assets summary strip.
    let c = &manifest.contributes;
    let mut asset_pills: Vec<AnyElement> = Vec::new();
    if !c.views.is_empty() {
        asset_pills.push(
            muted_pill(
                locale.tr_fmt(
                    "{count} UI views",
                    "{count} 个原生视图",
                    "{count} 個原生檢視",
                    &[("count", c.views.len().to_string())],
                ),
                false,
                theme,
            )
            .into_element(),
        );
    }
    if !c.themes.is_empty() {
        asset_pills.push(
            muted_pill(
                locale.tr_fmt(
                    "{count} themes",
                    "{count} 套主题",
                    "{count} 套主題",
                    &[("count", c.themes.len().to_string())],
                ),
                false,
                theme,
            )
            .into_element(),
        );
    }
    if !c.mcp_servers.is_empty() {
        asset_pills.push(
            muted_pill(
                locale.tr_fmt(
                    "{count} MCP servers",
                    "{count} 个 MCP 服务",
                    "{count} 個 MCP 服務",
                    &[("count", c.mcp_servers.len().to_string())],
                ),
                false,
                theme,
            )
            .into_element(),
        );
    }
    if !c.skills.is_empty() {
        asset_pills.push(
            muted_pill(
                locale.tr_fmt(
                    "{count} Skills",
                    "{count} 个 Skill",
                    "{count} 個 Skill",
                    &[("count", c.skills.len().to_string())],
                ),
                false,
                theme,
            )
            .into_element(),
        );
    }
    if !c.prompts.is_empty() {
        asset_pills.push(
            muted_pill(
                locale.tr_fmt(
                    "{count} Prompts",
                    "{count} 条提示词",
                    "{count} 條提示詞",
                    &[("count", c.prompts.len().to_string())],
                ),
                false,
                theme,
            )
            .into_element(),
        );
    }
    if !c.agent_tools.is_empty() {
        asset_pills.push(
            muted_pill(
                locale.tr_fmt(
                    "{count} Agent tools",
                    "{count} 个 Agent 工具",
                    "{count} 個 Agent 工具",
                    &[("count", c.agent_tools.len().to_string())],
                ),
                false,
                theme,
            )
            .into_element(),
        );
    }
    if !c.cloud_assistants.is_empty() {
        asset_pills.push(
            status_pill(
                locale.tr_fmt(
                    "{count} Cloud Assistants",
                    "{count} 个云端助手连接器",
                    "{count} 個雲端助手連接器",
                    &[("count", c.cloud_assistants.len().to_string())],
                ),
                theme.info,
                false,
                theme,
            )
            .into_element(),
        );
    }
    if !asset_pills.is_empty() {
        let mut strip = view().flex_row().flex_wrap().gap(px(6.0));
        for pill in asset_pills {
            strip = strip.child(pill);
        }
        col = col.child(section_card(
            Some(locale.tr("Included assets", "包含的资源与能力", "包含的資源與能力")),
            None,
            None,
            vec![view().p(px(12.0)).child(strip).into_element()],
            theme,
        ));
    }

    if !c.cloud_assistants.is_empty() {
        let mut allowed_hosts: Vec<String> = manifest
            .capabilities
            .network
            .http
            .iter()
            .map(|rule| rule.host.trim().to_ascii_lowercase())
            .filter(|h| !h.is_empty())
            .collect();
        for server in &c.mcp_servers {
            if let Some(url) = server.url.as_deref()
                && let Some(host) = url
                    .strip_prefix("https://")
                    .or_else(|| url.strip_prefix("http://"))
                    .and_then(|rest| rest.split('/').next())
                    .and_then(|hp| hp.split(':').next())
                    .filter(|h| !h.is_empty())
            {
                allowed_hosts.push(host.to_ascii_lowercase());
            }
        }
        allowed_hosts.sort();
        allowed_hosts.dedup();

        let has_local_workspace_cap = !manifest.capabilities.workspace.is_empty()
            || !manifest.capabilities.git.is_empty()
            || !manifest.capabilities.forge.is_empty();
        let hosts_summary = if allowed_hosts.is_empty() {
            locale
                .tr(
                    "Outbound hosts: none declared",
                    "出站域名：未声明",
                    "出站網域：未宣告",
                )
                .to_owned()
        } else {
            locale.tr_fmt(
                "Allowed HTTPS hosts: {hosts}",
                "允许的出站域名：{hosts}",
                "允許的出站網域：{hosts}",
                &[("hosts", allowed_hosts.join(", "))],
            )
        };
        let boundary_note = if has_local_workspace_cap {
            locale.tr(
                "Note: this plugin also requests local repository capabilities in Permissions",
                "提示：此插件还在权限列表中申请了本地工作区能力",
                "提示：此外掛也在權限清單中申請了本機工作區能力",
            )
        } else {
            locale.tr(
                "No local workspace, Git, or terminal access",
                "无本地工作区、Git 或终端访问权限",
                "無本機工作區、Git 或終端機存取權限",
            )
        };

        let mut ca_rows: Vec<AnyElement> = Vec::new();
        ca_rows.push(
            view()
                .w_full()
                .px(px(14.0))
                .py(px(10.0))
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .child(status_pill(
                    boundary_note,
                    if has_local_workspace_cap {
                        theme.warning
                    } else {
                        theme.success
                    },
                    false,
                    theme,
                ))
                .child(muted_pill(hosts_summary, true, theme))
                .into_element(),
        );

        let lifecycle = installed_detail.map(|d| d.plugin.lifecycle_state);
        for contrib in &c.cloud_assistants {
            let connector_id = contrib.connector_id(&manifest.id).ok();
            let connected_count = connector_id
                .as_ref()
                .map(|cid| {
                    plugins
                        .cloud_assistant_accounts
                        .iter()
                        .filter(|acc| &acc.connector_id == cid)
                        .count()
                })
                .unwrap_or(0);
            let auth_label = match contrib.auth.kind {
                vibex_core::CloudAssistantAuthKind::ApiKey => {
                    locale.tr("API Key", "API Key 凭据", "API Key 憑證")
                }
                vibex_core::CloudAssistantAuthKind::OAuthPkce => "OAuth 2.0 (PKCE)",
                vibex_core::CloudAssistantAuthKind::OAuthDevice => "OAuth 2.0 (Device)",
                vibex_core::CloudAssistantAuthKind::PluginGuided => {
                    locale.tr("Plugin managed", "插件托管登录", "外掛託管登入")
                }
            };
            let connected_note = if connected_count > 0 {
                locale.tr_fmt(
                    "{auth} · {count} connected account(s) in Bot Space",
                    "{auth} · Bot 空间已连接 {count} 个账号",
                    "{auth} · Bot 空間已連線 {count} 個帳號",
                    &[
                        ("auth", auth_label.to_owned()),
                        ("count", connected_count.to_string()),
                    ],
                )
            } else {
                locale.tr_fmt(
                    "{auth} · {desc}",
                    "{auth} · {desc}",
                    "{auth} · {desc}",
                    &[
                        ("auth", auth_label.to_owned()),
                        ("desc", contrib.description.clone()),
                    ],
                )
            };

            let trailing: AnyElement = match (lifecycle, connector_id) {
                (Some(PluginLifecycleState::Enabled), Some(cid)) => {
                    let b = bridge.clone();
                    accent_cta_btn(
                        locale.tr("Connect account", "连接账号", "連線帳號"),
                        Some(icons::bot()),
                        false,
                        26.0,
                        theme,
                        move || {
                            b.send(ManagementCommand::OpenConnectCloudAssistant {
                                connector_id: cid.clone(),
                            })
                        },
                    )
                }
                (Some(PluginLifecycleState::DisabledByAdvisory), _) => status_pill(
                    locale.tr(
                        "Blocked by security advisory",
                        "已因安全通告停用",
                        "已因安全通告停用",
                    ),
                    theme.danger,
                    true,
                    theme,
                )
                .into_element(),
                (Some(_), _) => muted_pill(
                    locale.tr(
                        "Enable plugin to connect",
                        "启用插件后可连接",
                        "啟用外掛後可連線",
                    ),
                    false,
                    theme,
                )
                .into_element(),
                (None, _) => muted_pill(
                    locale.tr(
                        "Install plugin to connect",
                        "安装插件后可连接",
                        "安裝外掛後可連線",
                    ),
                    false,
                    theme,
                )
                .into_element(),
            };

            ca_rows.push(setting_row(
                contrib.display_name.clone(),
                Some(connected_note),
                trailing,
                false,
                false,
                theme,
            ));
        }

        col = col.child(section_card(
            Some(locale.tr(
                "Cloud Assistant connectors",
                "云端助手连接器",
                "雲端助手連接器",
            )),
            None,
            None,
            ca_rows,
            theme,
        ));
    }

    // Launchable `nsh(js)` UI views when this plugin is installed and enabled.
    if !c.views.is_empty()
        && let Some(detail) = installed_detail
        && detail.plugin.lifecycle_state == PluginLifecycleState::Enabled
    {
        let mut view_rows: Vec<AnyElement> = Vec::new();
        for contrib in &c.views {
            let pid = detail.plugin.plugin_id.as_str().to_string();
            let vid = contrib.id.clone();
            let b = bridge.clone();
            view_rows.push(setting_row(
                contrib.title.clone(),
                Some(format!("{:?} · {}", contrib.slot, contrib.entry)),
                secondary_btn(
                    locale.tr("Open view", "打开视图", "開啟檢視"),
                    None,
                    false,
                    false,
                    26.0,
                    theme,
                    move || {
                        b.send(ManagementCommand::OpenPluginView {
                            plugin_id: pid.clone(),
                            view_id: vid.clone(),
                        })
                    },
                ),
                false,
                false,
                theme,
            ));
        }
        col = col.child(section_card(
            Some(locale.tr("Interactive views", "交互视图入口", "互動檢視入口")),
            None,
            None,
            view_rows,
            theme,
        ));
    }

    // Preview screenshots gallery (installed local files or marketplace CDN).
    let screenshots: &[PluginResolvedScreenshot] = installed_detail
        .filter(|d| !d.screenshots.is_empty())
        .map(|d| d.screenshots.as_slice())
        .or_else(|| market_detail.map(|m| m.screenshots.as_slice()))
        .unwrap_or(&[]);
    if !screenshots.is_empty() {
        let lightbox_items: Vec<(String, Option<String>)> = screenshots
            .iter()
            .map(|shot| {
                let cap = shot.caption.as_deref().map(|c| {
                    super::localized_plugin_text(c, &shot.caption_locales, locale).to_owned()
                });
                (shot.url.clone(), cap)
            })
            .collect();

        let mut gallery = view()
            .w_full()
            .p(px(14.0))
            .flex_row()
            .flex_wrap()
            .gap(px(12.0));
        for (idx, shot) in screenshots.iter().enumerate() {
            let cap_text = shot
                .caption
                .as_deref()
                .map(|c| super::localized_plugin_text(c, &shot.caption_locales, locale).to_owned());
            let items_for_click = lightbox_items.clone();
            let mut card = view()
                .flex_1()
                .min_w(px(260.0))
                .max_w(px(420.0))
                .rounded(px(10.0))
                .overflow_hidden()
                .bg(theme.tile_surface)
                .border_1()
                .border_color(theme.card_border)
                .flex_col()
                .cursor_pointer()
                .on_press(move |_: &PressEvent| {
                    local
                        .screenshot_lightbox
                        .set(Some((items_for_click.clone(), idx)));
                })
                .child(
                    view()
                        .w_full()
                        .h(px(184.0))
                        .bg(theme.surface_subtle)
                        .overflow_hidden()
                        .child(
                            image(ImageSrc::from(shot.url.clone()))
                                .w_full()
                                .h_full()
                                .object_fit(ResizeMode::Cover)
                                .fade_duration(120.0),
                        ),
                );
            if let Some(caption) = cap_text.filter(|c| !c.trim().is_empty()) {
                card = card.child(
                    view().w_full().px(px(10.0)).py(px(8.0)).child(
                        text(caption)
                            .text_size(px(11.5))
                            .text_color(theme.fg_secondary)
                            .truncate(),
                    ),
                );
            }
            gallery = gallery.child(card);
        }
        col = col.child(section_card(
            Some(locale.tr("Screenshots", "效果预览", "效果預覽")),
            None,
            None,
            vec![gallery.into_element()],
            theme,
        ));
    }

    // Localized README Markdown with relative images rewritten and click-to-zoom.
    let readme = resolve_localized_readme(installed_detail, market_detail, locale);
    if let Some(md) = readme.filter(|s| !s.trim().is_empty()) {
        col = col.child(section_card(
            Some("README"),
            None,
            None,
            vec![
                view()
                    .p(px(14.0))
                    .child(markdown_view_with_image_press(
                        md.to_owned(),
                        "",
                        theme,
                        move |url| {
                            local.external_link_confirm.set(Some(url));
                        },
                        move |src, alt| {
                            let cap = (!alt.trim().is_empty()).then_some(alt);
                            local.screenshot_lightbox.set(Some((vec![(src, cap)], 0)));
                        },
                    ))
                    .into_element(),
            ],
            theme,
        ));
    }

    // External links routed through the phishing confirmation modal.
    let mut link_rows: Vec<AnyElement> = Vec::new();
    if let Some(repo) = manifest.repository.clone() {
        let r = repo.clone();
        link_rows.push(setting_row(
            locale.tr("Source repository", "源码仓库", "原始碼儲存庫"),
            Some(repo),
            ghost_btn(
                locale.tr("Open link", "打开链接", "開啟連結"),
                Some(icons::external_link()),
                false,
                false,
                26.0,
                theme,
                move || local.external_link_confirm.set(Some(r.clone())),
            ),
            false,
            false,
            theme,
        ));
    }
    if let Some(home) = manifest.homepage.clone() {
        let h = home.clone();
        link_rows.push(setting_row(
            locale.tr("Homepage", "项目主页", "專案首頁"),
            Some(home),
            ghost_btn(
                locale.tr("Open link", "打开链接", "開啟連結"),
                Some(icons::external_link()),
                false,
                false,
                26.0,
                theme,
                move || local.external_link_confirm.set(Some(h.clone())),
            ),
            false,
            false,
            theme,
        ));
    }
    if !manifest.publisher.trim().is_empty() && manifest.publisher != "local" {
        let publisher_filter = manifest.publisher.clone();
        let b_pub = bridge.clone();
        link_rows.push(setting_row(
            locale.tr("Publisher catalog", "发布者作品", "發佈者作品"),
            Some(format!("@{}", manifest.publisher)),
            ghost_btn(
                locale.tr("View more", "查看全部", "檢視全部"),
                Some(icons::search()),
                false,
                false,
                26.0,
                theme,
                move || {
                    b_pub.send(ManagementCommand::FilterMarketByPublisher {
                        publisher: publisher_filter.clone(),
                    });
                },
            ),
            false,
            false,
            theme,
        ));
    }
    if market_detail.is_some()
        || installed_detail
            .is_some_and(|d| d.plugin.source_kind == vibex_core::PluginSourceKind::Marketplace)
    {
        let report_url = format!(
            "https://github.com/vibex-ai/vibex-plugins/issues/new?title=Report+plugin:+{}",
            manifest.id.as_str()
        );
        link_rows.push(setting_row(
            locale.tr("Safety & abuse", "安全与举报", "安全與檢舉"),
            Some(
                locale
                    .tr(
                        "Report a malicious, broken, or infringing marketplace listing",
                        "向官方安全团队举报可疑、恶意或违规的市场插件",
                        "向官方安全團隊檢舉可疑、惡意或違規的市集外掛",
                    )
                    .to_string(),
            ),
            ghost_btn(
                locale.tr("Report listing", "举报插件", "檢舉外掛"),
                Some(icons::shield_alert()),
                false,
                false,
                26.0,
                theme,
                move || local.external_link_confirm.set(Some(report_url.clone())),
            ),
            false,
            false,
            theme,
        ));
    }
    if !link_rows.is_empty() {
        col = col.child(section_card(
            Some(locale.tr("Links & verification", "链接与溯源", "連結與溯源")),
            None,
            None,
            link_rows,
            theme,
        ));
    }

    col.into_element()
}

fn render_settings_tab(
    snap: &ManagementSnapshot,
    detail: &PluginDetailResponse,
    is_local: bool,
    local: PluginsLocalState,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let plugin = &detail.plugin;
    let pid = plugin.plugin_id.as_str().to_string();
    let any_busy = snap.plugins.busy_action.is_some();
    let oauth_connecting = super::is_plugin_action_busy(&snap.plugins, &pid, "oauth");
    let oauth_disconnecting = super::is_plugin_action_busy(&snap.plugins, &pid, "oauth_disconnect");
    let saving_secret = super::is_plugin_action_busy(&snap.plugins, &pid, "save_secret");
    let saving_settings = super::is_plugin_action_busy(&snap.plugins, &pid, "save_settings");
    let mut col = view().w_full().flex_col().gap(px(16.0));

    // General runtime toggles (Agent tools exposure & Auto-update policy).
    let mut general_rows: Vec<AnyElement> = Vec::new();
    if !plugin.manifest.contributes.mcp_servers.is_empty()
        || !plugin.manifest.contributes.agent_tools.is_empty()
    {
        let pid_t = pid.clone();
        let next_expose = !plugin.expose_tools_to_agents;
        let b_t = bridge.clone();
        general_rows.push(setting_row(
            locale.tr("Expose tools to Agents", "向 Agent 暴露插件工具", "向 Agent 暴露外掛工具"),
            Some(
                locale
                    .tr(
                        "When turned off, MCP tools are hidden from Agents while keeping plugin themes and UI active.",
                        "关闭后对所有 Agent 隐藏该插件的 MCP 工具，但主题与界面面板继续保持可用。",
                        "關閉後對所有 Agent 隱藏該外掛的 MCP 工具，但主題與介面面板繼續保持可用。",
                    )
                    .to_string(),
            ),
            toggle_switch(plugin.expose_tools_to_agents, any_busy, theme, move || {
                b_t.send(ManagementCommand::SetPluginToolsExposed {
                    plugin_id: pid_t.clone(),
                    expose: next_expose,
                })
            }),
            false,
            false,
            theme,
        ));
    }

    let policy_locked = plugin.pinned_version.is_some()
        || matches!(
            plugin.source_kind,
            vibex_core::PluginSourceKind::LocalDirectory | vibex_core::PluginSourceKind::AiAuthored
        );
    let mut policy_btns = view().flex_row().items_center().gap(px(4.0));
    for policy in [
        PluginAutoUpdatePolicy::Default,
        PluginAutoUpdatePolicy::Auto,
        PluginAutoUpdatePolicy::Manual,
    ] {
        let pid_p = pid.clone();
        let b_p = bridge.clone();
        policy_btns = policy_btns.child(ghost_btn(
            i18n::plugin_auto_update_label(policy, locale),
            None,
            plugin.auto_update_policy == policy,
            policy_locked || any_busy,
            26.0,
            theme,
            move || {
                b_p.send(ManagementCommand::SetPluginAutoUpdate {
                    plugin_id: pid_p.clone(),
                    policy,
                })
            },
        ));
    }
    general_rows.push(setting_row(
        locale.tr("Update policy", "自动更新策略", "自動更新策略"),
        Some(if policy_locked {
            locale
                .tr(
                    "Auto-update is paused while this plugin is pinned or loaded from a local folder.",
                    "已锁定版本或本地开发目录的插件不会自动更新。",
                    "已鎖定版本或本機開發資料夾的外掛不會自動更新。",
                )
                .to_string()
        } else {
            locale
                .tr(
                    "Updates that add new permissions always pause for explicit review.",
                    "凡新增权限的更新始终会暂停并等待你手动审核。",
                    "凡新增權限的更新始終會暫停並等待你手動審核。",
                )
                .to_string()
        }),
        policy_btns.into_element(),
        false,
        false,
        theme,
    ));

    col = col.child(section_card(
        Some(locale.tr("Lifecycle & tools", "生命周期与工具", "生命週期與工具")),
        None,
        None,
        general_rows,
        theme,
    ));

    // Plugin-level OAuth 2.0 connection card when declared in `contributes.oauth`.
    if let Some(oauth) = &plugin.manifest.contributes.oauth {
        let connected = detail
            .oauth_status
            .as_ref()
            .is_some_and(|status| status.connected);
        let account_label = detail
            .oauth_status
            .as_ref()
            .and_then(|s| s.account_label.as_deref())
            .filter(|s| !s.trim().is_empty());
        let subtitle = if connected {
            match (is_local, account_label) {
                (true, Some(label)) => locale.tr_fmt(
                    "Connected as {label}. OAuth tokens are stored in your OS Keychain and injected only by the host proxy.",
                    "已连接账号 {label}。OAuth 令牌存储在系统密钥链中，仅由宿主代理注入请求头。",
                    "已連線帳號 {label}。OAuth 權杖儲存在系統鑰匙圈中，僅由宿主代理注入請求標頭。",
                    &[("label", label.to_owned())],
                ),
                (true, None) => locale
                    .tr(
                        "Connected. OAuth tokens are stored in your OS Keychain and injected only by the host proxy.",
                        "已连接。OAuth 令牌存储在系统密钥链中，仅由宿主代理注入请求头。",
                        "已連線。OAuth 權杖儲存在系統鑰匙圈中，僅由宿主代理注入請求標頭。",
                    )
                    .to_owned(),
                (false, Some(label)) => locale.tr_fmt(
                    "Connected as {label}. OAuth tokens are stored on the remote runtime host and injected only by the host proxy.",
                    "已连接账号 {label}。OAuth 令牌保存在远程运行时宿主机，仅由宿主代理注入请求头。",
                    "已連線帳號 {label}。OAuth 權杖儲存在遠端執行階段主機，僅由主機代理注入請求標頭。",
                    &[("label", label.to_owned())],
                ),
                (false, None) => locale
                    .tr(
                        "Connected. OAuth tokens are stored on the remote runtime host and injected only by the host proxy.",
                        "已连接。OAuth 令牌保存在远程运行时宿主机，仅由宿主代理注入请求头。",
                        "已連線。OAuth 權杖儲存在遠端執行階段主機，僅由主機代理注入請求標頭。",
                    )
                    .to_owned(),
            }
        } else if oauth.grant_flow == vibex_core::PluginOAuthGrantFlow::ClientCredentials {
            locale.tr_fmt(
                "Connect {provider} directly using the configured Client ID and Client Secret (OAuth 2.0 client_credentials).",
                "使用已配置的 Client ID 与 Client Secret 直接获取 {provider} 访问令牌（OAuth 2.0 client_credentials）。",
                "使用已設定的 Client ID 與 Client Secret 直接取得 {provider} 存取權杖（OAuth 2.0 client_credentials）。",
                &[("provider", oauth.provider_name.clone())],
            )
        } else if oauth.grant_flow == vibex_core::PluginOAuthGrantFlow::DeviceCode {
            locale.tr_fmt(
                "Sign in to {provider} with a one-time device code in your browser (works on desktop and headless servers).",
                "通过一次性设备码在浏览器中完成 {provider} 授权（同时支持桌面与无头服务端）。",
                "透過一次性裝置碼在瀏覽器中完成 {provider} 授權（同時支援桌面與無頭伺服器）。",
                &[("provider", oauth.provider_name.clone())],
            )
        } else if oauth.redirect_mode == vibex_core::PluginOAuthRedirectMode::CustomScheme {
            locale.tr_fmt(
                "Authorize {provider} in your browser using the vibex:// custom callback URL.",
                "通过浏览器与 vibex:// 自定义协议回调完成 {provider} 授权。",
                "透過瀏覽器與 vibex:// 自訂協定回呼完成 {provider} 授權。",
                &[("provider", oauth.provider_name.clone())],
            )
        } else if is_local {
            locale.tr_fmt(
                "Authorize {provider} via your browser (local loopback callback) or configure an API token below.",
                "通过浏览器完成 {provider} 授权（本地回环回调），或在下方手动配置 API Token。",
                "透過瀏覽器完成 {provider} 授權（本機迴圈回呼），或在下方手動設定 API Token。",
                &[("provider", oauth.provider_name.clone())],
            )
        } else {
            locale.tr_fmt(
                "Authorize {provider} via your browser; tokens are exchanged and stored securely on the remote runtime host.",
                "通过本机浏览器完成 {provider} 授权，令牌将直接交换并安全保存在远程运行时宿主机。",
                "透過本機瀏覽器完成 {provider} 授權，權杖將直接交換並安全儲存在遠端執行階段主機。",
                &[("provider", oauth.provider_name.clone())],
            )
        };
        let pid_oauth = pid.clone();
        let b_oauth = bridge.clone();
        let oauth_control = if connected {
            let pid_disc = pid_oauth.clone();
            let b_disc = b_oauth.clone();
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(status_pill(
                    locale.tr("Connected", "已连接", "已連線"),
                    theme.success,
                    true,
                    theme,
                ))
                .child(super::loading_secondary_btn(
                    locale.tr("Disconnect", "断开连接", "中斷連線"),
                    locale.tr("Disconnecting...", "断开中...", "中斷中..."),
                    None,
                    oauth_disconnecting,
                    any_busy,
                    false,
                    28.0,
                    theme,
                    move || {
                        b_disc.send(ManagementCommand::DisconnectPluginOAuth {
                            plugin_id: pid_disc.clone(),
                        });
                    },
                ))
                .into_element()
        } else {
            super::loading_accent_cta_btn(
                locale.tr_fmt(
                    "Connect {provider}",
                    "连接 {provider}",
                    "連線 {provider}",
                    &[("provider", oauth.provider_name.clone())],
                ),
                locale.tr("Connecting...", "连接中...", "連線中..."),
                Some(icons::check()),
                oauth_connecting,
                any_busy,
                28.0,
                theme,
                move || {
                    b_oauth.send(ManagementCommand::ConnectPluginOAuth {
                        plugin_id: pid_oauth.clone(),
                    });
                },
            )
        };
        col = col.child(section_card(
            Some(locale.tr("OAuth connection", "OAuth 账号授权", "OAuth 帳號授權")),
            None,
            None,
            vec![setting_row(
                oauth.provider_name.clone(),
                Some(subtitle),
                oauth_control,
                false,
                false,
                theme,
            )],
            theme,
        ));
    }

    // Auto-generated schema settings form (non-secret + OS keychain secret fields).
    if let Some(properties) = plugin
        .manifest
        .contributes
        .settings_schema
        .as_ref()
        .and_then(|s| s.get("properties"))
        .and_then(Value::as_object)
        && !properties.is_empty()
    {
        let mut form_rows: Vec<AnyElement> = Vec::new();
        for (key, prop) in properties {
            let title = localized_schema_string(prop, "title", "titleLocales", locale)
                .unwrap_or_else(|| key.clone());
            let desc = localized_schema_string(prop, "description", "descriptionLocales", locale);
            let is_secret = prop.get("format").and_then(Value::as_str) == Some("secret");
            let prop_type = prop.get("type").and_then(Value::as_str).unwrap_or("string");

            if is_secret {
                let existing_secret = detail.secrets.iter().find(|s| s.setting_key == *key);
                let hint = existing_secret
                    .filter(|s| s.setup_state == "configured")
                    .map(|s| {
                        locale.tr_fmt(
                            "OS Keychain ({hint})",
                            "系统密钥链 ({hint})",
                            "系統鑰匙圈 ({hint})",
                            &[("hint", s.redacted_hint.clone())],
                        )
                    })
                    .unwrap_or_else(|| {
                        locale
                            .tr("Not configured", "未配置密钥", "未設定金鑰")
                            .to_string()
                    });
                let scoped = scoped_setting_key(&pid, key);
                let scoped_read = scoped.clone();
                let scoped_change = scoped.clone();
                let scoped_save = scoped.clone();
                let k_save = key.clone();
                let pid_sec = pid.clone();
                let b_sec = bridge.clone();
                let reveal = local.secret_reveal_signal(&scoped);
                let control = view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(secret_field(
                        move || {
                            local
                                .secret_drafts
                                .get()
                                .get(&scoped_read)
                                .cloned()
                                .unwrap_or_default()
                        },
                        hint,
                        reveal,
                        false,
                        Some(210.0),
                        theme,
                        move |v| {
                            let mut map = local.secret_drafts.get_untracked();
                            map.insert(scoped_change.clone(), v);
                            local.secret_drafts.set(map);
                        },
                        None,
                    ))
                    .child(super::loading_secondary_btn(
                        locale.tr("Save", "保存", "儲存"),
                        locale.tr("Saving...", "保存中...", "儲存中..."),
                        None,
                        saving_secret,
                        any_busy,
                        false,
                        28.0,
                        theme,
                        move || {
                            let mut map = local.secret_drafts.get_untracked();
                            let val = map.remove(&scoped_save).filter(|s| !s.trim().is_empty());
                            local.secret_drafts.set(map);
                            reveal.set(false);
                            b_sec.send(ManagementCommand::SavePluginSecret {
                                plugin_id: pid_sec.clone(),
                                setting_key: k_save.clone(),
                                plaintext_value: val,
                            });
                        },
                    ))
                    .into_element();
                form_rows.push(setting_row(title, desc, control, false, false, theme));
            } else if prop_type == "boolean" {
                let current_bool = detail
                    .settings
                    .iter()
                    .find(|s| s.setting_key == *key)
                    .and_then(|s| s.value.as_bool())
                    .or_else(|| prop.get("default").and_then(Value::as_bool))
                    .unwrap_or(false);
                let k_b = key.clone();
                let pid_b = pid.clone();
                let b_b = bridge.clone();
                form_rows.push(setting_row(
                    title,
                    desc,
                    toggle_switch(current_bool, any_busy, theme, move || {
                        let mut values = BTreeMap::new();
                        values.insert(k_b.clone(), Value::Bool(!current_bool));
                        b_b.send(ManagementCommand::SavePluginSettings {
                            plugin_id: pid_b.clone(),
                            values,
                        });
                    }),
                    false,
                    false,
                    theme,
                ));
            } else {
                let saved_str = detail
                    .settings
                    .iter()
                    .find(|s| s.setting_key == *key)
                    .map(|s| match &s.value {
                        Value::String(text) => text.clone(),
                        other => other.to_string(),
                    })
                    .or_else(|| {
                        prop.get("default").map(|v| match v {
                            Value::String(text) => text.clone(),
                            other => other.to_string(),
                        })
                    })
                    .unwrap_or_default();

                // Render compact selector pills when a string setting declares a
                // short JSON Schema `enum` list.
                let enum_choices: Option<Vec<String>> = (prop_type == "string")
                    .then(|| prop.get("enum").and_then(Value::as_array))
                    .flatten()
                    .and_then(|arr| {
                        if arr.is_empty() || arr.len() > 6 {
                            return None;
                        }
                        arr.iter()
                            .map(|v| v.as_str().map(ToOwned::to_owned))
                            .collect::<Option<Vec<_>>>()
                    });

                if let Some(choices) = enum_choices {
                    let mut pills = view().flex_row().flex_wrap().items_center().gap(px(6.0));
                    for choice in choices {
                        let active = choice == saved_str;
                        let k_e = key.clone();
                        let pid_e = pid.clone();
                        let b_e = bridge.clone();
                        let val_e = choice.clone();
                        pills = pills.child(if active {
                            accent_cta_btn(choice, None, any_busy, 26.0, theme, || {})
                        } else {
                            secondary_btn(choice, None, any_busy, false, 26.0, theme, move || {
                                let mut values = BTreeMap::new();
                                values.insert(k_e.clone(), Value::String(val_e.clone()));
                                b_e.send(ManagementCommand::SavePluginSettings {
                                    plugin_id: pid_e.clone(),
                                    values,
                                });
                            })
                        });
                    }
                    form_rows.push(setting_row(
                        title,
                        desc,
                        pills.into_element(),
                        false,
                        false,
                        theme,
                    ));
                    continue;
                }

                let scoped = scoped_setting_key(&pid, key);
                let scoped_read = scoped.clone();
                let scoped_err = scoped.clone();
                let scoped_change = scoped.clone();
                let scoped_save = scoped.clone();
                let k_save = key.clone();
                let pid_s = pid.clone();
                let saved_for_read = saved_str.clone();
                let saved_fallback = saved_str;
                let prop_schema = prop.clone();
                let b_s = bridge.clone();
                let row_controls = view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(text_field(
                        move || {
                            local
                                .settings_drafts
                                .get()
                                .get(&scoped_read)
                                .cloned()
                                .unwrap_or_else(|| saved_for_read.clone())
                        },
                        key.clone(),
                        prop_type == "integer" || prop_type == "number",
                        false,
                        false,
                        Some(210.0),
                        theme,
                        move |v| {
                            let mut map = local.settings_drafts.get_untracked();
                            map.insert(scoped_change.clone(), v);
                            local.settings_drafts.set(map);
                            let mut errs = local.settings_errors.get_untracked();
                            if errs.remove(&scoped_change).is_some() {
                                local.settings_errors.set(errs);
                            }
                        },
                    ))
                    .child(super::loading_secondary_btn(
                        locale.tr("Save", "保存", "儲存"),
                        locale.tr("Saving...", "保存中...", "儲存中..."),
                        None,
                        saving_settings,
                        any_busy,
                        false,
                        28.0,
                        theme,
                        move || {
                            let raw = local
                                .settings_drafts
                                .get_untracked()
                                .get(&scoped_save)
                                .cloned()
                                .unwrap_or_else(|| saved_fallback.clone());
                            match parse_schema_setting_value(&prop_schema, &raw, locale) {
                                Ok(typed_val) => {
                                    let mut errs = local.settings_errors.get_untracked();
                                    if errs.remove(&scoped_save).is_some() {
                                        local.settings_errors.set(errs);
                                    }
                                    let mut values = BTreeMap::new();
                                    values.insert(k_save.clone(), typed_val);
                                    b_s.send(ManagementCommand::SavePluginSettings {
                                        plugin_id: pid_s.clone(),
                                        values,
                                    });
                                }
                                Err(err_msg) => {
                                    let mut errs = local.settings_errors.get_untracked();
                                    errs.insert(scoped_save.clone(), err_msg);
                                    local.settings_errors.set(errs);
                                }
                            }
                        },
                    ));
                let error_slot = dynamic(move || {
                    local
                        .settings_errors
                        .get()
                        .get(&scoped_err)
                        .cloned()
                        .map(|err_msg| {
                            vec![
                                text(err_msg)
                                    .text_size(px(11.0))
                                    .text_color(theme.danger)
                                    .into_element(),
                            ]
                        })
                        .unwrap_or_default()
                });
                let control_col = view()
                    .flex_col()
                    .items_end()
                    .gap(px(4.0))
                    .child(row_controls)
                    .child(error_slot);
                form_rows.push(setting_row(
                    title,
                    desc,
                    control_col.into_element(),
                    false,
                    false,
                    theme,
                ));
            }
        }
        col = col.child(section_card(
            Some(locale.tr("Plugin settings", "插件参数配置", "外掛參數設定")),
            Some(locale.tr(
                "Secret values stay in your OS Keychain and are never read by Agents.",
                "密钥类字段存储在系统密钥链中，绝不会对 Agent 暴露明文。",
                "金鑰類欄位儲存在系統鑰匙圈中，絕不會對 Agent 暴露明文。",
            )),
            None,
            form_rows,
            theme,
        ));
    }

    // Scheduled polling triggers (`contributes.schedules`) with per-schedule enable switches.
    if !plugin.manifest.contributes.schedules.is_empty() {
        let mut schedule_rows: Vec<AnyElement> = Vec::new();
        for sched in &plugin.manifest.contributes.schedules {
            let setting_key = vibex_core::plugin_schedule_enabled_setting_key(&sched.id);
            let enabled_now = detail
                .settings
                .iter()
                .find(|s| s.setting_key == setting_key)
                .and_then(|s| s.value.as_bool())
                .unwrap_or(sched.enabled_by_default);
            let pid_sched = pid.clone();
            let b_sched = bridge.clone();
            let subtitle = locale.tr_fmt(
                "Runs tool `{tool}` every {secs}s",
                "每 {secs} 秒调用工具 `{tool}`",
                "每 {secs} 秒呼叫工具 `{tool}`",
                &[
                    ("tool", sched.tool_name.clone()),
                    ("secs", sched.interval_secs.max(60).to_string()),
                ],
            );
            let title = if sched.description.trim().is_empty() {
                sched.id.clone()
            } else {
                sched.description.trim().to_owned()
            };
            schedule_rows.push(setting_row(
                title,
                Some(subtitle),
                toggle_switch(enabled_now, any_busy, theme, move || {
                    let mut values = BTreeMap::new();
                    values.insert(setting_key.clone(), Value::Bool(!enabled_now));
                    b_sched.send(ManagementCommand::SavePluginSettings {
                        plugin_id: pid_sched.clone(),
                        values,
                    });
                }),
                false,
                false,
                theme,
            ));
        }
        col = col.child(section_card(
            Some(locale.tr(
                "Scheduled triggers",
                "定时轮询触发器",
                "定時輪詢觸發器",
            )),
            Some(locale.tr(
                "Runs only while this plugin is enabled. Minimum interval is 60 seconds with automatic failure backoff.",
                "仅在插件启用时运行；最小间隔 60 秒，失败时自动退避。",
                "僅在外掛啟用時執行；最小間隔 60 秒，失敗時自動退避。",
            )),
            None,
            schedule_rows,
            theme,
        ));
    }

    // Inbound webhooks (`contributes.webhooks`) summary with route path & secret readiness.
    if !plugin.manifest.contributes.webhooks.is_empty() {
        let mut webhook_rows: Vec<AnyElement> = Vec::new();
        for hook in &plugin.manifest.contributes.webhooks {
            let route_path = format!("/webhooks/plugins/{}/{}", plugin.slug, hook.id);
            let secret_ready = detail
                .secrets
                .iter()
                .any(|s| s.setting_key == hook.secret_setting && s.setup_state == "configured");
            let auth_label = match hook.auth_kind {
                vibex_core::PluginWebhookAuthKind::HmacSha256 => "HMAC-SHA256",
                vibex_core::PluginWebhookAuthKind::BearerToken => "Bearer",
                vibex_core::PluginWebhookAuthKind::StaticHeader => "Header",
            };
            let badge_color = if secret_ready {
                theme.success
            } else {
                theme.warning
            };
            let badge_text = if secret_ready {
                locale.tr("Secret ready", "签名密钥已就绪", "簽章金鑰已就緒")
            } else {
                locale.tr("Secret required", "需先配置签名密钥", "需先設定簽章金鑰")
            };
            let title = if hook.description.trim().is_empty() {
                hook.id.clone()
            } else {
                hook.description.trim().to_owned()
            };
            let desc = format!(
                "POST {route_path} · {auth_label} · secret: {}",
                hook.secret_setting
            );
            webhook_rows.push(setting_row(
                title,
                Some(desc),
                status_pill(badge_text, badge_color, true, theme).into_element(),
                false,
                false,
                theme,
            ));
        }
        col = col.child(section_card(
            Some(locale.tr("Inbound webhooks", "入站 Webhook", "入站 Webhook")),
            Some(locale.tr(
                "Served on vibex-server when --webhook-bind is enabled. Payloads are signature-verified before reaching the plugin sandbox.",
                "由开启 --webhook-bind 的 vibex-server 接收；所有请求先经宿主常量时间验签后再投递至插件沙箱。",
                "由開啟 --webhook-bind 的 vibex-server 接收；所有請求先經主機常數時間驗簽後再投遞至外掛沙盒。",
            )),
            None,
            webhook_rows,
            theme,
        ));
    }

    // Per-Agent enablement matrices for MCP servers & Skills projected by this plugin.
    let owner_tag = format!("plugin:{}", plugin.plugin_id.as_str());
    let owned_mcps: Vec<&vibex_core::McpServer> = snap
        .mcp
        .servers
        .iter()
        .filter(|s| s.tags.iter().any(|t| t == &owner_tag))
        .collect();
    let owned_skills: Vec<&vibex_core::Skill> = snap
        .skills
        .skills
        .iter()
        .filter(|s| s.tags.iter().any(|t| t == &owner_tag))
        .collect();

    if !owned_mcps.is_empty() || !owned_skills.is_empty() {
        let added_agents: Vec<&crate::bridge::AgentTargetInfo> =
            snap.agents.iter().filter(|a| a.added).collect();
        let mcp_busy = snap.mcp.busy_action.is_some();
        for server in owned_mcps {
            let server_id = server.id.as_str().to_string();
            let matrix_rows: Vec<MatrixAgentRow> = added_agents
                .iter()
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
            let b_all = bridge.clone();
            col = col.child(
                view()
                    .w_full()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        text(format!("MCP · {}", server.display_name))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg_secondary),
                    )
                    .child(agent_enablement_matrix_card(
                        matrix_rows,
                        mcp_busy,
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
                    )),
            );
        }

        let skill_busy = snap.skills.busy_action.is_some();
        for skill in owned_skills {
            let skill_id = skill.id.as_str().to_string();
            let matrix_rows: Vec<MatrixAgentRow> = added_agents
                .iter()
                .map(|agent| {
                    let entry = skill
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
            let id_one = skill_id.clone();
            let b_one = bridge.clone();
            let id_all = skill_id;
            let b_all = bridge.clone();
            col = col.child(
                view()
                    .w_full()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        text(format!("Skill · {}", skill.display_name))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg_secondary),
                    )
                    .child(agent_enablement_matrix_card(
                        matrix_rows,
                        skill_busy,
                        locale,
                        theme,
                        move |agent_id, enabled| {
                            b_one.send(ManagementCommand::SetSkillAgentEnabled {
                                id: id_one.clone(),
                                agent_id,
                                enabled,
                            });
                        },
                        move |enabled| {
                            b_all.send(ManagementCommand::SetSkillAllAgentsEnabled {
                                id: id_all.clone(),
                                enabled,
                            });
                        },
                    )),
            );
        }
    }

    col.into_element()
}

fn render_permissions_tab(
    plugins: &crate::bridge::PluginsSlice,
    manifest: &PluginManifest,
    installed_detail: Option<&PluginDetailResponse>,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let any_busy = plugins.busy_action.is_some();
    let keys = manifest.capabilities.canonical_keys();
    let has_stdio_mcp = manifest
        .contributes
        .mcp_servers
        .iter()
        .any(|s| s.transport.eq_ignore_ascii_case("stdio"));
    let has_private_network = !manifest.capabilities.network.private_hosts.is_empty();
    let has_event_triggers = !manifest.contributes.webhooks.is_empty()
        || !manifest.contributes.schedules.is_empty()
        || !manifest.contributes.im_channels.is_empty();
    if keys.is_empty() && !has_stdio_mcp && !has_event_triggers {
        return empty_state(
            icons::shield_check(),
            locale.tr("No special permissions required", "无需特殊权限", "無需特殊權限"),
            Some(
                locale
                    .tr(
                        "This plugin declares zero filesystem, network, or Agent execution capabilities.",
                        "该插件未申请任何文件写入、网络访问或 Agent 调用权限。",
                        "該外掛未申請任何檔案寫入、網路存取或 Agent 呼叫權限。",
                    )
                    .to_string(),
            ),
            None,
            theme,
        );
    }

    let granted_map: BTreeMap<&str, bool> = installed_detail
        .map(|d| {
            d.permissions
                .iter()
                .map(|g| (g.capability_key.as_str(), g.granted))
                .collect()
        })
        .unwrap_or_default();

    let mut read_rows = Vec::new();
    let mut modify_rows = Vec::new();
    let mut operate_rows = Vec::new();

    for key in keys {
        let granted = granted_map.get(key.as_str()).copied().unwrap_or(true);
        let control: AnyElement = if let Some(detail) = installed_detail {
            let pid = detail.plugin.plugin_id.as_str().to_string();
            let k = key.clone();
            let b = bridge.clone();
            toggle_switch(granted, any_busy, theme, move || {
                let mut grants = BTreeMap::new();
                grants.insert(k.clone(), !granted);
                b.send(ManagementCommand::SetPluginPermissions {
                    plugin_id: pid.clone(),
                    grants,
                });
            })
        } else {
            muted_pill(locale.tr("Declared", "清单声明", "清單聲明"), false, theme).into_element()
        };
        let row = setting_row(key.clone(), None, control, false, false, theme);
        match classify_plugin_permission_tier(&key) {
            PluginPermissionRiskTier::Read => read_rows.push(row),
            PluginPermissionRiskTier::Modify => modify_rows.push(row),
            PluginPermissionRiskTier::Operate => operate_rows.push(row),
        }
    }

    let mut col = view().w_full().flex_col().gap(px(14.0));
    if has_stdio_mcp {
        col = col.child(callout_banner(
            icons::shield_alert(),
            locale
                .tr(
                    "Local stdio MCP process: executes outside the QuickJS sandbox with scrubbed environment variables and OS sandboxing when available. Only enable trusted plugins.",
                    "本地 stdio MCP 子进程：运行在 QuickJS 沙箱之外（宿主会剥离敏感环境变量并在支持平台上启用系统沙箱）。请仅对可信插件启用。",
                    "本地 stdio MCP 子程序：執行於 QuickJS 沙盒之外（宿主會剝離敏感環境變數並在支援平台上啟用系統沙盒）。請僅對可信外掛啟用。",
                )
                .to_string(),
            theme.warning,
            None,
            theme,
        ));
    }
    if has_private_network {
        col = col.child(callout_banner(
            icons::shield_alert(),
            locale
                .tr(
                    "Private / LAN network access: this plugin requests access to self-hosted or internal hosts. Cloud instance metadata endpoints remain blocked.",
                    "内网 / 自托管网络访问：该插件申请访问内网或自托管主机。云元数据高危地址仍将被强制拦截。",
                    "內網 / 自託管網路存取：該外掛申請存取內網或自託管主機。雲端中繼資料高危位址仍將被強制攔截。",
                )
                .to_string(),
            theme.warning,
            None,
            theme,
        ));
    }
    if !read_rows.is_empty() {
        col = col.child(section_card(
            Some(locale.tr("Read", "只读权限", "唯讀權限")),
            None,
            None,
            read_rows,
            theme,
        ));
    }
    if !modify_rows.is_empty() {
        col = col.child(section_card(
            Some(locale.tr("Modify", "可修改权限", "可修改權限")),
            None,
            None,
            modify_rows,
            theme,
        ));
    }
    if !operate_rows.is_empty() {
        col = col.child(section_card(
            Some(locale.tr("Operate", "可操作与网络权限", "可操作與網路權限")),
            None,
            None,
            operate_rows,
            theme,
        ));
    }
    col.into_element()
}

fn render_versions_tab(
    plugins: &crate::bridge::PluginsSlice,
    installed_detail: Option<&PluginDetailResponse>,
    market_detail: Option<&PluginMarketDetail>,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let any_busy = plugins.busy_action.is_some();
    let installed_plugin = installed_detail.map(|d| &d.plugin);
    let mut rows: Vec<AnyElement> = Vec::new();

    if let Some(m) = market_detail {
        for ver in &m.versions {
            let is_current = installed_plugin.is_some_and(|p| p.installed_version == ver.version);
            let is_pinned = installed_plugin.and_then(|p| p.pinned_version.as_deref())
                == Some(ver.version.as_str());
            let mut title_row = view().flex_row().items_center().gap(px(6.0)).child(
                text(format!("v{}", ver.version))
                    .text_size(px(13.0))
                    .font_family(SharedString::from("monospace"))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg),
            );
            if is_current {
                title_row = title_row.child(status_pill(
                    locale.tr("Current", "当前版本", "目前版本"),
                    theme.success,
                    true,
                    theme,
                ));
            }
            if is_pinned {
                title_row = title_row.child(status_pill(
                    locale.tr("Pinned", "已锁定", "已鎖定"),
                    theme.info,
                    false,
                    theme,
                ));
            }
            if !ver.compatible {
                title_row = title_row.child(status_pill(
                    locale.tr_fmt(
                        "Requires Vibex >= {v}",
                        "需 Vibex >= {v}",
                        "需 Vibex >= {v}",
                        &[("v", ver.min_vibex_version.clone())],
                    ),
                    theme.warning,
                    false,
                    theme,
                ));
            }

            let action: AnyElement = if is_current || ver.withdrawn || !ver.compatible {
                muted_pill(
                    if ver.withdrawn {
                        locale.tr("Withdrawn", "已撤回", "已撤回")
                    } else if is_current {
                        locale.tr("Active", "使用中", "使用中")
                    } else {
                        locale.tr("Incompatible", "不兼容", "不相容")
                    },
                    false,
                    theme,
                )
                .into_element()
            } else if let Some(inst) = installed_plugin {
                let pid = inst.plugin_id.as_str().to_string();
                let target = ver.version.clone();
                let b = bridge.clone();
                let switching = super::is_plugin_action_busy(plugins, &pid, "switch");
                super::loading_secondary_btn(
                    locale.tr("Switch to version", "切换至此版本", "切換至此版本"),
                    locale.tr("Switching...", "切换中...", "切換中..."),
                    None,
                    switching,
                    any_busy,
                    false,
                    26.0,
                    theme,
                    move || {
                        b.send(ManagementCommand::SwitchPluginVersion {
                            plugin_id: pid.clone(),
                            target_version: target.clone(),
                            approved_new_permissions: false,
                        })
                    },
                )
            } else {
                let pid = m.entry.plugin_id.as_str().to_string();
                let target = ver.version.clone();
                let b = bridge.clone();
                let inspecting = super::is_plugin_action_busy(plugins, &pid, "inspect");
                let installing = super::is_plugin_action_busy(plugins, &pid, "install")
                    || super::is_plugin_action_busy(plugins, &pid, "install_apply");
                super::loading_secondary_btn(
                    locale.tr("Install", "安装", "安裝"),
                    if inspecting {
                        locale.tr("Checking...", "检查中...", "檢查中...")
                    } else {
                        locale.tr("Installing...", "安装中...", "安裝中...")
                    },
                    None,
                    inspecting || installing,
                    any_busy,
                    false,
                    26.0,
                    theme,
                    move || {
                        b.send(ManagementCommand::RequestPluginInstall {
                            plugin_id: Some(pid.clone()),
                            version: Some(target.clone()),
                            source_uri: None,
                            apply_theme: false,
                        })
                    },
                )
            };

            rows.push(
                view()
                    .w_full()
                    .px(px(14.0))
                    .py(px(10.0))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        view().flex_col().gap(px(3.0)).child(title_row).child(
                            text(ver.release_notes.clone().unwrap_or_else(|| {
                                format!("SHA-256: {}", &ver.sha256[..ver.sha256.len().min(12)])
                            }))
                            .text_size(px(12.0))
                            .text_color(theme.fg_muted)
                            .truncate(),
                        ),
                    )
                    .child(action)
                    .into_element(),
            );
        }
    } else if let Some(detail) = installed_detail {
        for ver in &detail.versions {
            let is_current = detail.plugin.installed_version == ver.version;
            let pid = detail.plugin.plugin_id.as_str().to_string();
            let target = ver.version.clone();
            let b = bridge.clone();
            let action = if is_current {
                status_pill(
                    locale.tr("Current", "当前版本", "目前版本"),
                    theme.success,
                    true,
                    theme,
                )
                .into_element()
            } else {
                let switching = super::is_plugin_action_busy(plugins, &pid, "switch");
                super::loading_secondary_btn(
                    locale.tr("Switch to version", "切换至此版本", "切換至此版本"),
                    locale.tr("Switching...", "切换中...", "切換中..."),
                    None,
                    switching,
                    any_busy,
                    false,
                    26.0,
                    theme,
                    move || {
                        b.send(ManagementCommand::SwitchPluginVersion {
                            plugin_id: pid.clone(),
                            target_version: target.clone(),
                            approved_new_permissions: false,
                        })
                    },
                )
            };
            rows.push(
                view()
                    .w_full()
                    .px(px(14.0))
                    .py(px(10.0))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        view()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                text(format!("v{}", ver.version))
                                    .text_size(px(13.0))
                                    .font_family(SharedString::from("monospace"))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.fg),
                            )
                            .child(
                                text(ver.install_dir.clone())
                                    .text_size(px(11.5))
                                    .font_family(SharedString::from("monospace"))
                                    .text_color(theme.fg_muted)
                                    .truncate(),
                            ),
                    )
                    .child(action)
                    .into_element(),
            );
        }
    }

    section_card(
        Some(locale.tr("Release history", "版本历史", "版本歷史")),
        None,
        None,
        rows,
        theme,
    )
    .into_element()
}

fn format_plugin_diagnostics_clipboard_text(
    detail: &PluginDetailResponse,
    runtime_diagnostics: Option<&PluginRuntimeDiagnosticsView>,
) -> String {
    let p = &detail.plugin;
    let mut lines = vec![
        format!("plugin_id: {}", p.plugin_id.as_str()),
        format!("version: {}", p.installed_version),
        format!("lifecycle_state: {:?}", p.lifecycle_state),
        format!("source_kind: {:?}", p.source_kind),
        format!("content_sha256: {}", p.active_content_sha256),
    ];
    if let Some(code) = p.last_error_code.as_deref() {
        lines.push(format!(
            "last_error: {code}: {}",
            p.last_error_message.as_deref().unwrap_or_default()
        ));
    }
    if let Some(rt) = runtime_diagnostics {
        lines.push(format!(
            "mounts: active={} total={}",
            rt.active_mounts, rt.total_mounts
        ));
        lines.push(format!(
            "rpc: allowed={} denied={}",
            rt.rpc_allowed_count, rt.rpc_denied_count
        ));
        lines.push(format!(
            "reloads: {} errors: {}",
            rt.reload_count, rt.error_count
        ));
        lines.push(format!(
            "warm_worker: active={} hits={} misses={}",
            rt.warm_worker_active, rt.warm_worker_hits, rt.warm_worker_misses
        ));
        if let Some(err) = rt.last_error.as_deref() {
            lines.push(format!("last_sandbox_error: {err}"));
        }
        if !rt.rpc_traces.is_empty() {
            lines.push("--- recent_rpc_traces ---".to_owned());
            for trace in rt.rpc_traces.iter().rev().take(20) {
                lines.push(format!(
                    "[{}] {} {}",
                    trace.status, trace.method, trace.summary
                ));
            }
        }
        if !rt.recent_logs.is_empty() {
            lines.push("--- recent_logs ---".to_owned());
            for entry in rt.recent_logs.iter().rev().take(30) {
                lines.push(format!(
                    "[{}] ({}) {}: {}",
                    entry.level, entry.source, entry.code, entry.message
                ));
            }
        }
    }
    lines.join("\n")
}

fn render_diagnostics_tab(
    plugins: &crate::bridge::PluginsSlice,
    detail: &PluginDetailResponse,
    runtime_diagnostics: Option<&PluginRuntimeDiagnosticsView>,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let p: &InstalledPlugin = &detail.plugin;
    let pid = p.plugin_id.as_str().to_string();
    let any_busy = plugins.busy_action.is_some();
    let testing_webhook = super::is_plugin_action_busy(plugins, &pid, "webhook_test");
    let copy_payload = format_plugin_diagnostics_clipboard_text(detail, runtime_diagnostics);
    let has_logs = runtime_diagnostics.is_some_and(|rt| !rt.recent_logs.is_empty());
    let pid_copy = pid.clone();
    let b_copy = bridge.clone();
    let pid_clear = pid.clone();
    let b_clear = bridge.clone();
    let diag_actions = view()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(secondary_btn(
            locale.tr("Copy diagnostics", "复制诊断信息", "複製診斷資訊"),
            Some(icons::copy()),
            false,
            false,
            26.0,
            theme,
            move || {
                b_copy.send(ManagementCommand::CopyPluginDiagnostics {
                    plugin_id: pid_copy.clone(),
                    payload: copy_payload.clone(),
                });
            },
        ))
        .child(ghost_btn(
            locale.tr("Clear logs", "清空日志", "清除日誌"),
            Some(icons::trash()),
            false,
            !has_logs,
            26.0,
            theme,
            move || {
                b_clear.send(ManagementCommand::ClearPluginDiagnostics {
                    plugin_id: pid_clear.clone(),
                });
            },
        ))
        .into_element();
    let mut rows = vec![
        kv_row(
            locale.tr("Lifecycle state", "运行状态", "執行狀態"),
            i18n::plugin_lifecycle_label(p.lifecycle_state, locale),
            false,
            theme,
        ),
        kv_row(
            locale.tr("Source", "来源", "來源"),
            i18n::plugin_source_label(p.source_kind, locale),
            false,
            theme,
        ),
        kv_row(
            "Content SHA-256",
            p.active_content_sha256.clone(),
            true,
            theme,
        ),
    ];
    if let Some(uri) = p.source_uri.as_deref() {
        rows.push(kv_row(
            locale.tr("Install path / URI", "安装路径 / 来源", "安裝路徑 / 來源"),
            uri,
            true,
            theme,
        ));
    }
    if let Some(rt) = runtime_diagnostics {
        rows.push(kv_row(
            locale.tr("Active mounted views", "活跃视图数", "活躍檢視數"),
            locale.tr_fmt(
                "{active} (total {total})",
                "{active}（累计 {total}）",
                "{active}（累計 {total}）",
                &[
                    ("active", rt.active_mounts.to_string()),
                    ("total", rt.total_mounts.to_string()),
                ],
            ),
            true,
            theme,
        ));
        rows.push(kv_row(
            locale.tr(
                "HostChannel RPC calls",
                "HostChannel RPC 统计",
                "HostChannel RPC 統計",
            ),
            locale.tr_fmt(
                "{allowed} allowed / {denied} denied",
                "{allowed} 次放行 / {denied} 次拒绝",
                "{allowed} 次放行 / {denied} 次拒絕",
                &[
                    ("allowed", rt.rpc_allowed_count.to_string()),
                    ("denied", rt.rpc_denied_count.to_string()),
                ],
            ),
            true,
            theme,
        ));
        rows.push(kv_row(
            locale.tr(
                "Hot reloads / errors",
                "热重载 / 异常次数",
                "熱重載 / 異常次數",
            ),
            locale.tr_fmt(
                "{reloads} reloads / {errors} errors",
                "{reloads} 次重载 / {errors} 次异常",
                "{reloads} 次重載 / {errors} 次異常",
                &[
                    ("reloads", rt.reload_count.to_string()),
                    ("errors", rt.error_count.to_string()),
                ],
            ),
            true,
            theme,
        ));
        rows.push(kv_row(
            locale.tr(
                "Background QuickJS worker",
                "后台 QuickJS 热复用池",
                "背景 QuickJS 熱重用池",
            ),
            locale.tr_fmt(
                "{state} · {hits} warm hits / {misses} cold starts",
                "{state} · {hits} 次热命中 / {misses} 次冷启动",
                "{state} · {hits} 次熱命中 / {misses} 次冷啟動",
                &[
                    (
                        "state",
                        if rt.warm_worker_active {
                            locale.tr("Warm", "已预热", "已預熱").to_owned()
                        } else {
                            locale.tr("Idle", "空闲", "閒置").to_owned()
                        },
                    ),
                    ("hits", rt.warm_worker_hits.to_string()),
                    ("misses", rt.warm_worker_misses.to_string()),
                ],
            ),
            true,
            theme,
        ));
        if let Some(last_err) = rt.last_error.as_deref() {
            rows.push(kv_row(
                locale.tr("Last sandbox error", "最近沙箱异常", "最近沙箱異常"),
                last_err.to_owned(),
                true,
                theme,
            ));
        }
    }
    if let Some(code) = p.last_error_code.as_deref() {
        rows.push(kv_row(
            locale.tr("Last error", "最近错误", "最近錯誤"),
            format!(
                "{code}: {}",
                p.last_error_message.as_deref().unwrap_or_default()
            ),
            true,
            theme,
        ));
    }

    let mut col = view().w_full().flex_col().gap(px(14.0)).child(section_card(
        Some(locale.tr("Runtime diagnostics", "运行时诊断", "執行階段診斷")),
        None,
        Some(diag_actions),
        rows,
        theme,
    ));

    if let Some(rt) = runtime_diagnostics
        && !rt.rpc_traces.is_empty()
    {
        let trace_rows: Vec<AnyElement> = rt
            .rpc_traces
            .iter()
            .rev()
            .take(24)
            .map(|trace| {
                let detail_text = if trace.summary.is_empty() {
                    trace.status.clone()
                } else {
                    format!("[{}] {}", trace.status, trace.summary)
                };
                kv_row(trace.method.clone(), detail_text, true, theme)
            })
            .collect();
        col = col.child(section_card(
            Some(locale.tr(
                "HostChannel RPC timeline",
                "HostChannel RPC 调用时间轴",
                "HostChannel RPC 呼叫時間軸",
            )),
            None,
            None,
            trace_rows,
            theme,
        ));
    }

    if let Some(rt) = runtime_diagnostics
        && !rt.kv_entries.is_empty()
    {
        let kv_rows: Vec<AnyElement> = rt
            .kv_entries
            .iter()
            .take(24)
            .map(|item| kv_row(item.key.clone(), item.value_preview.clone(), true, theme))
            .collect();
        col = col.child(section_card(
            Some(locale.tr(
                "Plugin KV storage inspector",
                "插件 KV 存储查看器",
                "外掛 KV 儲存檢視器",
            )),
            None,
            None,
            kv_rows,
            theme,
        ));
    }

    if !p.manifest.contributes.webhooks.is_empty() {
        let mut webhook_rows = Vec::new();
        for wh in &p.manifest.contributes.webhooks {
            let pid_sim = pid.clone();
            let hook_id = wh.id.clone();
            let b_sim = bridge.clone();
            let route = format!("POST /webhooks/plugins/{}/{}", p.slug, wh.id);
            webhook_rows.push(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        view()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                text(wh.id.clone())
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.fg),
                            )
                            .child(text(route).text_size(px(11.0)).text_color(theme.fg_muted)),
                    )
                    .child(super::loading_secondary_btn(
                        locale.tr("Send test event", "模拟触发", "模擬觸發"),
                        locale.tr("Sending...", "触发中...", "觸發中..."),
                        None,
                        testing_webhook,
                        p.lifecycle_state != PluginLifecycleState::Enabled || any_busy,
                        false,
                        24.0,
                        theme,
                        move || {
                            b_sim.send(ManagementCommand::SimulatePluginWebhook {
                                plugin_id: pid_sim.clone(),
                                hook_id: hook_id.clone(),
                            });
                        },
                    ))
                    .into_element(),
            );
        }
        col = col.child(section_card(
            Some(locale.tr(
                "Webhook test simulator",
                "Webhook 模拟触发器",
                "Webhook 模擬觸發器",
            )),
            None,
            None,
            webhook_rows,
            theme,
        ));
    }

    if let Some(rt) = runtime_diagnostics
        && !rt.recent_logs.is_empty()
    {
        let log_rows: Vec<AnyElement> = rt
            .recent_logs
            .iter()
            .rev()
            .take(30)
            .map(|entry| {
                kv_row(
                    format!("[{}] {}", entry.level, entry.code),
                    format!("({}) {}", entry.source, entry.message),
                    true,
                    theme,
                )
            })
            .collect();
        col = col.child(section_card(
            Some(locale.tr(
                "Recent sandbox events",
                "最近沙箱诊断日志",
                "最近沙箱診斷日誌",
            )),
            None,
            None,
            log_rows,
            theme,
        ));
    }

    if !detail.advisories.is_empty() {
        for adv in &detail.advisories {
            col = col.child(callout_banner(
                icons::shield_alert(),
                format!("{} ({:?}): {}", adv.advisory_id, adv.severity, adv.reason),
                theme.danger,
                None,
                theme,
            ));
        }
    }

    col.into_element()
}

fn lifecycle_color(state: PluginLifecycleState, theme: NshTheme) -> Hsla {
    match state {
        PluginLifecycleState::Enabled => theme.success,
        PluginLifecycleState::Disabled => theme.fg_muted,
        PluginLifecycleState::PendingApproval | PluginLifecycleState::Incompatible => theme.warning,
        PluginLifecycleState::DisabledByAdvisory | PluginLifecycleState::Error => theme.danger,
    }
}

fn resolve_localized_readme<'a>(
    installed_detail: Option<&'a PluginDetailResponse>,
    market_detail: Option<&'a PluginMarketDetail>,
    locale: NshLocale,
) -> Option<&'a str> {
    let pick_from = |default_md: Option<&'a str>, locales: &'a BTreeMap<String, String>| {
        if !locales.is_empty() {
            let localized = super::localized_plugin_text("", locales, locale);
            if !localized.trim().is_empty() {
                return Some(localized);
            }
        }
        default_md.filter(|s| !s.trim().is_empty())
    };
    installed_detail
        .and_then(|d| pick_from(d.readme_markdown.as_deref(), &d.readme_locales))
        .or_else(|| {
            market_detail.and_then(|m| pick_from(m.readme_markdown.as_deref(), &m.readme_locales))
        })
}

fn localized_schema_string(
    prop: &Value,
    base_key: &str,
    locales_key: &str,
    locale: NshLocale,
) -> Option<String> {
    let x_key = format!("x-{locales_key}");
    let map = prop
        .get(locales_key)
        .or_else(|| prop.get(&x_key))
        .and_then(Value::as_object);
    if let Some(obj) = map {
        let mut locales = BTreeMap::new();
        for (k, v) in obj {
            if let Some(s) = v.as_str() {
                locales.insert(k.clone(), s.to_owned());
            }
        }
        let localized = super::localized_plugin_text("", &locales, locale);
        if !localized.trim().is_empty() {
            return Some(localized.to_owned());
        }
    }
    prop.get(base_key)
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
}

fn scoped_setting_key(plugin_id: &str, setting_key: &str) -> String {
    format!("{plugin_id}\0{setting_key}")
}

fn format_schema_bound(bound: f64) -> String {
    if bound.fract() == 0.0 {
        format!("{bound:.0}")
    } else {
        bound.to_string()
    }
}

fn parse_schema_setting_value(prop: &Value, raw: &str, locale: NshLocale) -> Result<Value, String> {
    let prop_type = prop.get("type").and_then(Value::as_str).unwrap_or("string");
    match prop_type {
        "integer" => {
            let trimmed = raw.trim();
            let parsed = trimmed.parse::<i64>().map_err(|_| {
                locale
                    .tr("Enter a whole number", "请输入有效整数", "請輸入有效整數")
                    .to_string()
            })?;
            if let Some(min) = prop.get("minimum").and_then(Value::as_f64)
                && (parsed as f64) < min
            {
                return Err(locale.tr_fmt(
                    "Must be at least {min}",
                    "不能小于 {min}",
                    "不能小於 {min}",
                    &[("min", format_schema_bound(min))],
                ));
            }
            if let Some(max) = prop.get("maximum").and_then(Value::as_f64)
                && (parsed as f64) > max
            {
                return Err(locale.tr_fmt(
                    "Must be at most {max}",
                    "不能大于 {max}",
                    "不能大於 {max}",
                    &[("max", format_schema_bound(max))],
                ));
            }
            Ok(Value::from(parsed))
        }
        "number" => {
            let trimmed = raw.trim();
            let parsed = trimmed
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
                .ok_or_else(|| {
                    locale
                        .tr("Enter a valid number", "请输入有效数字", "請輸入有效數字")
                        .to_string()
                })?;
            if let Some(min) = prop.get("minimum").and_then(Value::as_f64)
                && parsed < min
            {
                return Err(locale.tr_fmt(
                    "Must be at least {min}",
                    "不能小于 {min}",
                    "不能小於 {min}",
                    &[("min", format_schema_bound(min))],
                ));
            }
            if let Some(max) = prop.get("maximum").and_then(Value::as_f64)
                && parsed > max
            {
                return Err(locale.tr_fmt(
                    "Must be at most {max}",
                    "不能大于 {max}",
                    "不能大於 {max}",
                    &[("max", format_schema_bound(max))],
                ));
            }
            let number = serde_json::Number::from_f64(parsed).ok_or_else(|| {
                locale
                    .tr("Enter a valid number", "请输入有效数字", "請輸入有效數字")
                    .to_string()
            })?;
            Ok(Value::Number(number))
        }
        _ => {
            if let Some(allowed) = prop.get("enum").and_then(Value::as_array) {
                let choices: Vec<&str> = allowed.iter().filter_map(Value::as_str).collect();
                if !choices.is_empty() && !choices.contains(&raw) {
                    return Err(locale.tr_fmt(
                        "Must be one of: {choices}",
                        "必须是以下可选值之一：{choices}",
                        "必須是以下可選值之一：{choices}",
                        &[("choices", choices.join(", "))],
                    ));
                }
            }
            Ok(Value::String(raw.to_owned()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn scoped_setting_keys_isolate_identical_field_names_across_plugins() {
        let a = scoped_setting_key("acme.alpha", "apiKey");
        let b = scoped_setting_key("acme.beta", "apiKey");
        assert_ne!(a, b);
    }

    #[test]
    fn parse_schema_setting_value_validates_integers_numbers_and_enums() {
        let int_schema = json!({ "type": "integer", "minimum": 1, "maximum": 60 });
        assert_eq!(
            parse_schema_setting_value(&int_schema, " 15 ", NshLocale::En).unwrap(),
            json!(15)
        );
        assert!(parse_schema_setting_value(&int_schema, "abc", NshLocale::En).is_err());
        assert!(parse_schema_setting_value(&int_schema, "0", NshLocale::En).is_err());
        assert!(parse_schema_setting_value(&int_schema, "61", NshLocale::En).is_err());

        let num_schema = json!({ "type": "number", "minimum": 0.0, "maximum": 1.0 });
        assert_eq!(
            parse_schema_setting_value(&num_schema, "0.75", NshLocale::En).unwrap(),
            json!(0.75)
        );
        assert!(parse_schema_setting_value(&num_schema, "NaN", NshLocale::En).is_err());
        assert!(parse_schema_setting_value(&num_schema, "1.5", NshLocale::En).is_err());

        let enum_schema = json!({ "type": "string", "enum": ["fast", "balanced", "accurate"] });
        assert_eq!(
            parse_schema_setting_value(&enum_schema, "balanced", NshLocale::En).unwrap(),
            json!("balanced")
        );
        assert!(parse_schema_setting_value(&enum_schema, "bogus", NshLocale::En).is_err());
    }
}
