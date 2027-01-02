//! Shared Provider 4-Tab detail workbench:
//! `Overview`, `Keys`, `Models`, and `Settings` (`Advanced`).
//!
//! Domain invariants (`docs/specs/surfaces/provider-workbench.md`):
//! - Zero price/cost/quota/balance displays anywhere.
//! - Shared Provider Delete lives ONLY in the `Settings` tab Danger Zone.
//! - `Allow self-signed TLS` is locked off for catalogued non-local providers.

use std::sync::Arc;

use nsh_base::button;
use nsh_core::prelude::*;
use vibex_nsh_ui::{
    FilterChipItem, NshLocale, NshTheme, SegmentItem, UnderlineTabItem, brand_mark_slot,
    callout_banner, centered_stage, danger_btn, filter_chip_bar, ghost_btn, icon_btn, icons,
    multiline_field, muted_pill, primary_btn, search_bar, secondary_btn, secret_field,
    section_card, segmented_control, status_badge, text_field, toggle_switch, tonal_tile,
    tonal_tooltip, underline_tabs, with_alpha,
};

use crate::{
    bridge::{
        ManagementBridge, ManagementCommand, ManagementSnapshot, ProviderBehaviourPatch,
        ProviderCredentialView, ProviderDetailTab, ProviderDetailView, ProviderExtraBodyRow,
        format_compact_tokens, wire_api_short_label,
    },
    overlays::ConfirmModalState,
    providers::{
        ProvidersLocalState, health_tone_color,
        model_editor::render_inline_model_editor,
        provider_form::{
            build_provider_form_submit, field_pair, labeled_field, render_provider_form_sections,
        },
        strategy_label, ws_agent_bindings_section, ws_kpi_strip, ws_page_header, ws_stat_tile,
        ws_traffic_card,
    },
    shared::{PROVIDERS_STAGE_MAX_WIDTH, centered_full_height_stage},
};

pub fn render_provider_detail(
    snap: Arc<ManagementSnapshot>,
    local: ProvidersLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let Some(detail) = snap.providers_section.selected_provider.clone() else {
        return view().size(px(0.0)).into_element();
    };
    let locale = snap.locale;
    let p = snap.providers_section.clone();
    let active_tab = p.provider_tab;
    let busy = p.busy;

    // ── Sticky Identity Header ───────────────────────────────────────────
    let mut title_row = view()
        .w_full()
        .min_w(px(0.0))
        .overflow_hidden()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(
            text(detail.display_name.clone())
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .text_size(px(18.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg)
                .truncate(),
        );
    if !detail.enabled {
        title_row = title_row.child(muted_pill(
            locale.tr("Off", "已停用", "已停用"),
            false,
            theme,
        ));
    }
    if detail.route_groups_only {
        title_row = title_row.child(muted_pill(
            locale.tr("Route groups only", "仅用于路由组", "僅用於路由組"),
            false,
            theme,
        ));
    }

    let health_color = health_tone_color(detail.health_tone, theme);
    let facts = vec![
        text(detail.endpoint_url.clone())
            .flex_shrink(1.0)
            .min_w(px(0.0))
            .text_size(px(11.5))
            .font_family(SharedString::from("monospace"))
            .text_color(theme.fg_muted)
            .truncate()
            .into_element(),
        text(locale.tr_fmt(
            "{n} models",
            "{n} 个模型",
            "{n} 個模型",
            &[("n", detail.model_count.to_string())],
        ))
        .text_size(px(11.5))
        .tabular_nums()
        .text_color(theme.fg_muted)
        .into_element(),
        view()
            .flex_row()
            .items_center()
            .gap(px(5.0))
            .child(view().size(px(6.0)).rounded_full().bg(health_color))
            .child(
                text(detail.health_label.clone())
                    .text_size(px(11.5))
                    .text_color(health_color),
            )
            .into_element(),
    ];

    let pid_en = detail.id.clone();
    let next_en = !detail.enabled;
    let b_en = bridge.clone();

    let pid_test = detail.id.clone();
    let b_test = bridge.clone();

    let pid_fav = detail.id.clone();
    let b_fav = bridge.clone();

    let pid_fetch = detail.id.clone();
    let b_fetch = bridge.clone();

    let header_actions = vec![
        toggle_switch(detail.enabled, busy, theme, move || {
            b_en.send(ManagementCommand::SetSharedProviderEnabled {
                profile_id: pid_en.clone(),
                enabled: next_en,
            });
        }),
        secondary_btn(
            if detail.testing {
                locale.tr("Testing", "测试中", "測試中")
            } else {
                locale.tr("Test", "测试", "測試")
            },
            Some(icons::activity()),
            busy || detail.testing,
            true,
            28.0,
            theme,
            move || {
                b_test.send(ManagementCommand::TestSharedProvider {
                    profile_id: pid_test.clone(),
                });
            },
        ),
        view()
            .tooltip(tonal_tooltip(
                if detail.favorite {
                    locale.tr("Remove from favorites", "取消收藏", "取消收藏")
                } else {
                    locale.tr("Favorite", "收藏置顶", "收藏置頂")
                },
                theme,
            ))
            .child(icon_btn(
                if detail.favorite {
                    icons::star_filled()
                } else {
                    icons::star()
                },
                28.0,
                14.0,
                if detail.favorite {
                    theme.warning
                } else {
                    theme.fg_muted
                },
                false,
                theme,
                move || {
                    b_fav.send(ManagementCommand::ToggleProviderFavorite {
                        profile_id: pid_fav.clone(),
                    });
                },
            ))
            .into_element(),
        secondary_btn(
            if detail.fetching_models {
                locale.tr("Fetching", "拉取中", "拉取中")
            } else {
                locale.tr("Fetch models", "拉取模型", "拉取模型")
            },
            Some(icons::download()),
            busy || detail.fetching_models,
            true,
            28.0,
            theme,
            move || {
                b_fetch.send(ManagementCommand::FetchSharedProviderModels {
                    profile_id: pid_fetch.clone(),
                });
            },
        ),
    ];

    let header = ws_page_header(
        brand_mark_slot(&detail.brand_identity, true, 40.0, 22.0, theme).into_element(),
        title_row.into_element(),
        facts,
        header_actions,
        theme,
    );

    // ── Underline Tab Strip ──────────────────────────────────────────────
    let tab_idx = match active_tab {
        ProviderDetailTab::Overview => 0,
        ProviderDetailTab::Keys => 1,
        ProviderDetailTab::Models => 2,
        ProviderDetailTab::Settings => 3,
    };
    let b_tab = bridge.clone();
    let tabs = underline_tabs(
        vec![
            UnderlineTabItem::new(locale.tr("Overview", "概览", "概覽")),
            UnderlineTabItem::new(locale.tr("Keys", "密钥", "金鑰"))
                .with_badge(detail.key_count.to_string()),
            UnderlineTabItem::new(locale.tr("Models", "模型", "模型"))
                .with_badge(detail.model_count.to_string()),
            UnderlineTabItem::new(locale.tr("Settings", "设置", "設定")),
        ],
        tab_idx,
        theme,
        move |idx| {
            let tab = match idx {
                0 => ProviderDetailTab::Overview,
                1 => ProviderDetailTab::Keys,
                2 => ProviderDetailTab::Models,
                _ => ProviderDetailTab::Settings,
            };
            b_tab.send(ManagementCommand::SetProviderDetailTab { tab });
        },
    );

    // ── Body by Active Tab ───────────────────────────────────────────────
    let body: AnyElement = match active_tab {
        ProviderDetailTab::Overview => scroll()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .child(centered_stage(
                PROVIDERS_STAGE_MAX_WIDTH,
                24.0,
                view()
                    .w_full()
                    .pt(px(14.0))
                    .pb(px(28.0))
                    .flex_col()
                    .gap(px(16.0))
                    .child(render_overview_tab(
                        &detail,
                        p.traffic_range,
                        busy,
                        confirm_modal,
                        locale,
                        theme,
                        bridge,
                    )),
            ))
            .into_element(),
        ProviderDetailTab::Keys => scroll()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .child(centered_stage(
                PROVIDERS_STAGE_MAX_WIDTH,
                24.0,
                view()
                    .w_full()
                    .pt(px(14.0))
                    .pb(px(28.0))
                    .flex_col()
                    .gap(px(16.0))
                    .child(render_keys_tab(
                        &detail,
                        busy,
                        local,
                        confirm_modal,
                        locale,
                        theme,
                        bridge,
                    )),
            ))
            .into_element(),
        ProviderDetailTab::Models => centered_full_height_stage(
            PROVIDERS_STAGE_MAX_WIDTH,
            24.0,
            view()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .pt(px(14.0))
                .pb(px(18.0))
                .flex_col()
                .gap(px(12.0))
                .child(render_models_tab(
                    &detail, busy, local, locale, theme, bridge,
                )),
        )
        .into_element(),
        ProviderDetailTab::Settings => scroll()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .child(centered_stage(
                PROVIDERS_STAGE_MAX_WIDTH,
                24.0,
                view()
                    .w_full()
                    .pt(px(14.0))
                    .pb(px(28.0))
                    .flex_col()
                    .gap(px(16.0))
                    .child(render_settings_tab(
                        &detail,
                        busy,
                        local,
                        confirm_modal,
                        locale,
                        theme,
                        bridge,
                    )),
            ))
            .into_element(),
    };

    view()
        .size_full()
        .flex_col()
        .min_h(px(0.0))
        .min_w(px(0.0))
        .bg(theme.canvas_bg)
        .child(
            view()
                .w_full()
                .flex_shrink_0()
                .bg(theme.canvas_bg)
                .child(centered_stage(
                    PROVIDERS_STAGE_MAX_WIDTH,
                    24.0,
                    view()
                        .w_full()
                        .pt(px(20.0))
                        .pb(px(4.0))
                        .flex_col()
                        .gap(px(12.0))
                        .child(header)
                        .child(tabs),
                )),
        )
        .child(body)
        .into_element()
}

// ── Tab 1: Overview ──────────────────────────────────────────────────────────

fn render_overview_tab(
    detail: &ProviderDetailView,
    traffic_range: crate::bridge::TrafficRangeKind,
    busy: bool,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let bound_agents = detail.agent_bindings.iter().filter(|b| b.bound).count();
    let health_color = health_tone_color(detail.health_tone, theme);

    let kpi_row = ws_kpi_strip(
        vec![
            ws_stat_tile(
                locale.tr("Models", "模型", "模型"),
                detail.enabled_model_count.to_string(),
                locale.tr_fmt(
                    "{total} configured",
                    "共 {total} 个已配置",
                    "共 {total} 個已設定",
                    &[("total", detail.model_count.to_string())],
                ),
                None,
                theme,
            ),
            ws_stat_tile(
                locale.tr("Keys", "密钥", "金鑰"),
                detail.ready_key_count.to_string(),
                locale.tr_fmt(
                    "{total} stored",
                    "共 {total} 把密钥",
                    "共 {total} 把金鑰",
                    &[("total", detail.key_count.to_string())],
                ),
                (detail.key_count == 0).then_some(theme.warning),
                theme,
            ),
            ws_stat_tile(
                locale.tr("Health", "健康状态", "健康狀態"),
                detail.health_label.clone(),
                locale.tr("Latest check", "最近一次检测", "最近一次偵測"),
                Some(health_color),
                theme,
            ),
            ws_stat_tile(
                locale.tr("Agents", "绑定 Agent", "綁定 Agent"),
                bound_agents.to_string(),
                locale.tr(
                    "Can select this Provider",
                    "可使用此供应商",
                    "可使用此供應商",
                ),
                None,
                theme,
            ),
        ],
        theme,
    );

    let traffic_card = ws_traffic_card(
        &detail.traffic,
        traffic_range,
        None,
        locale,
        theme,
        bridge.clone(),
    );

    let agents_card = ws_agent_bindings_section(
        false,
        detail.id.clone(),
        &detail.agent_bindings,
        busy,
        confirm_modal,
        locale,
        theme,
        bridge.clone(),
    );

    // Route groups referencing this Provider
    let rg_rows: Vec<AnyElement> = if detail.route_groups.is_empty() {
        vec![
            view()
                .p(px(10.0))
                .child(
                    text(locale.tr(
                        "Not referenced by any route group yet.",
                        "尚未被任何路由组引用。",
                        "尚未被任何路由組引用。",
                    ))
                    .text_size(px(12.0))
                    .text_color(theme.fg_muted),
                )
                .into_element(),
        ]
    } else {
        detail
            .route_groups
            .iter()
            .map(|rg| {
                let rid = rg.id.clone();
                let b_open = bridge.clone();
                tonal_tile(theme)
                    .px(px(12.0))
                    .py(px(9.0))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .min_w(px(0.0))
                            .flex_1()
                            .child(muted_pill(format!("#{}", rg.priority), true, theme))
                            .child(
                                text(rg.display_name.clone())
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.fg)
                                    .truncate(),
                            )
                            .child(muted_pill(
                                strategy_label(rg.strategy, locale),
                                false,
                                theme,
                            )),
                    )
                    .child(ghost_btn(
                        locale.tr("Open", "打开", "開啟"),
                        Some(icons::chevron_right()),
                        false,
                        false,
                        26.0,
                        theme,
                        move || {
                            b_open.send(ManagementCommand::SelectWorkspaceRouteGroup {
                                route_id: rid.clone(),
                            });
                        },
                    ))
                    .into_element()
            })
            .collect()
    };

    let rg_card = section_card(
        Some(locale.tr("Route groups", "所属路由组", "所屬路由組")),
        Some(locale.tr(
            "Route groups that include models from this Provider.",
            "引用了该供应商模型的路由组。",
            "引用了該供應商模型的路由組。",
        )),
        None,
        rg_rows,
        theme,
    );

    view()
        .w_full()
        .flex_col()
        .gap(px(14.0))
        .child(kpi_row)
        .child(traffic_card)
        .child(agents_card)
        .child(rg_card)
        .into_element()
}

// ── Tab 2: Keys ──────────────────────────────────────────────────────────────

fn render_keys_tab(
    detail: &ProviderDetailView,
    busy: bool,
    local: ProvidersLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let key_count = detail.credentials.len();
    let mut rows: Vec<AnyElement> = Vec::new();

    if detail.credentials.is_empty() {
        rows.push(
            view()
                .p(px(12.0))
                .child(
                    text(locale.tr(
                        "No API keys stored for this Provider yet.",
                        "此供应商尚未配置任何 API 密钥。",
                        "此供應商尚未設定任何 API 金鑰。",
                    ))
                    .text_size(px(12.0))
                    .text_color(theme.fg_muted),
                )
                .into_element(),
        );
    } else {
        for cred in &detail.credentials {
            rows.push(render_credential_row(
                cred,
                key_count <= 1,
                busy,
                local,
                confirm_modal,
                locale,
                theme,
                bridge.clone(),
            ));
        }
    }

    let keys_list_card = section_card(
        Some(locale.tr("API Keys", "API 密钥池", "API 金鑰池")),
        Some(locale.tr(
            "Keys are rotated automatically on rate limits and errors.",
            "触发限流或错误时，网关会自动在密钥池中切换可用密钥。",
            "觸發限流或錯誤時，閘道會自動在金鑰池中切換可用金鑰。",
        )),
        None,
        rows,
        theme,
    );

    // Add Key (Single vs Paste multiple)
    let is_batch = local.key_add_mode_batch.get();
    let mode_toggle = segmented_control(
        vec![
            SegmentItem::text(locale.tr("Single key", "单个添加", "單個新增")),
            SegmentItem::text(locale.tr("Paste multiple", "批量粘贴", "批次貼上")),
        ],
        usize::from(is_batch),
        true,
        26.0,
        false,
        theme,
        move |idx| local.key_add_mode_batch.set(idx == 1),
    );

    let pid_add = detail.id.clone();
    let b_add = bridge;
    let add_body = if !is_batch {
        view()
            .w_full()
            .p(px(10.0))
            .flex_col()
            .gap(px(10.0))
            .child(field_pair(
                labeled_field(
                    locale.tr("API Key", "API 密钥", "API 金鑰"),
                    None,
                    secret_field(
                        move || local.key_add_secret.get(),
                        "sk-...",
                        local.key_add_secret_revealed,
                        true,
                        None,
                        theme,
                        move |v| local.key_add_secret.set(v),
                        None,
                    ),
                    theme,
                ),
                labeled_field(
                    locale.tr("Label (optional)", "标签（可选）", "標籤（可選）"),
                    None,
                    text_field(
                        move || local.key_add_name.get(),
                        locale.tr("e.g. Team key", "例如 团队主密钥", "例如 團隊主金鑰"),
                        false,
                        false,
                        true,
                        None,
                        theme,
                        move |v| local.key_add_name.set(v),
                    ),
                    theme,
                ),
            ))
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .justify_end()
                    .child(dynamic(move || {
                        let b_add = b_add.clone();
                        let pid_add = pid_add.clone();
                        primary_btn(
                            locale.tr("Add key", "添加密钥", "新增金鑰"),
                            Some(icons::plus()),
                            busy || local.key_add_secret.get().trim().is_empty(),
                            30.0,
                            theme,
                            move || {
                                let secret =
                                    local.key_add_secret.get_untracked().trim().to_string();
                                if secret.is_empty() {
                                    return;
                                }
                                let name = {
                                    let n = local.key_add_name.get_untracked().trim().to_string();
                                    (!n.is_empty()).then_some(n)
                                };
                                local.key_add_secret.set(String::new());
                                local.key_add_name.set(String::new());
                                b_add.send(ManagementCommand::AddProviderKey {
                                    profile_id: pid_add.clone(),
                                    secret,
                                    display_name: name,
                                });
                            },
                        )
                        .into_element()
                    })),
            )
            .into_element()
    } else {
        view()
            .w_full()
            .p(px(10.0))
            .flex_col()
            .gap(px(10.0))
            .child(multiline_field(
                move || local.key_batch_textarea.get(),
                locale.tr(
                    "Paste one API key per line (optional `label=sk-...`). Lines are cleared immediately after import.",
                    "每行粘贴一把密钥（支持 `名称=sk-...`）。提交后输入框会立即清空。",
                    "每行貼上一把金鑰（支援 `名稱=sk-...`）。提交後輸入框會立即清空。",
                ),
                true,
                84.0,
                true,
                theme,
                move |v| local.key_batch_textarea.set(v),
            ))
            .child(view().w_full().flex_row().justify_end().child(dynamic(move || {
                let b_add = b_add.clone();
                let pid_add = pid_add.clone();
                primary_btn(
                    locale.tr("Add keys", "批量添加", "批次新增"),
                    Some(icons::plus()),
                    busy || local.key_batch_textarea.get().trim().is_empty(),
                    30.0,
                    theme,
                    move || {
                        let raw = local.key_batch_textarea.get_untracked();
                        let lines: Vec<String> = raw
                            .lines()
                            .map(str::trim)
                            .filter(|l| !l.is_empty())
                            .map(ToOwned::to_owned)
                            .collect();
                        // Clear textarea immediately and never echo lines back.
                        local.key_batch_textarea.set(String::new());
                        if !lines.is_empty() {
                            b_add.send(ManagementCommand::AddProviderKeysBatch {
                                profile_id: pid_add.clone(),
                                lines,
                            });
                        }
                    },
                )
                .into_element()
            })))
            .into_element()
    };

    let add_card = section_card(
        Some(locale.tr("Add key", "添加密钥", "新增金鑰")),
        None,
        Some(mode_toggle),
        vec![add_body],
        theme,
    );

    view()
        .w_full()
        .flex_col()
        .gap(px(14.0))
        .child(keys_list_card)
        .child(add_card)
        .into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_credential_row(
    cred: &ProviderCredentialView,
    is_last_key: bool,
    busy: bool,
    local: ProvidersLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let revealed = cred.revealed_secret.is_some();
    let display_secret = cred
        .revealed_secret
        .clone()
        .unwrap_or_else(|| cred.masked_hint.clone());

    let pid_rev = cred.profile_id.clone();
    let cid_rev = cred.id.clone();
    let b_rev = bridge.clone();

    let pid_test = cred.profile_id.clone();
    let cid_test = cred.id.clone();
    let b_test = bridge.clone();

    let pid_en = cred.profile_id.clone();
    let cid_en = cred.id.clone();
    let next_en = !cred.enabled;
    let b_en = bridge.clone();

    let pid_pref = cred.profile_id.clone();
    let cid_pref = cred.id.clone();
    let b_pref = bridge.clone();

    let pid_rm = cred.profile_id.clone();
    let cid_rm = cred.id.clone();
    let b_rm = bridge.clone();

    let replacing = local.key_replace_target.get().as_deref() == Some(cred.id.as_str());
    let editing_scope = local.key_scope_target.get().as_deref() == Some(cred.id.as_str());
    let editing_limits = local.key_limits_target.get().as_deref() == Some(cred.id.as_str());

    let cid_rep_btn = cred.id.clone();
    let cid_scope_btn = cred.id.clone();
    let scope_seed = cred.scope_proxy_json.clone();
    let cid_lim_btn = cred.id.clone();
    let conc_seed = cred
        .max_concurrency
        .map(|v| v.to_string())
        .unwrap_or_default();
    let rpm_seed = cred.max_rpm.map(|v| v.to_string()).unwrap_or_default();

    let mut meta_badges = view().flex_row().items_center().flex_wrap().gap(px(5.0));
    if let Some(name) = cred.display_name.as_deref().filter(|s| !s.is_empty()) {
        meta_badges = meta_badges.child(
            text(name.to_string())
                .text_size(px(12.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg),
        );
    }
    if cred.preferred {
        meta_badges = meta_badges.child(status_badge(
            locale.tr("Preferred", "首选", "首選"),
            theme.primary,
        ));
    }
    if let Some(tag) = &cred.status_tag {
        meta_badges = meta_badges.child(status_badge(
            tag.clone(),
            health_tone_color(cred.status_tone, theme),
        ));
    }
    meta_badges = meta_badges.child(muted_pill(
        format!("{} tokens", format_compact_tokens(cred.tokens_used)),
        true,
        theme,
    ));

    let mut secret_line = view()
        .w_full()
        .min_w(px(0.0))
        .overflow_hidden()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(
            text(display_secret)
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .text_size(px(11.5))
                .font_family(SharedString::from("monospace"))
                .text_color(theme.fg_secondary)
                .truncate(),
        );
    if cred.can_reveal {
        secret_line = secret_line.child(icon_btn(
            if revealed {
                icons::eye_off()
            } else {
                icons::eye()
            },
            22.0,
            12.0,
            theme.fg_muted,
            cred.revealing,
            theme,
            move || {
                b_rev.send(ManagementCommand::RevealProviderKey {
                    profile_id: pid_rev.clone(),
                    credential_id: cid_rev.clone(),
                    reveal: !revealed,
                });
            },
        ));
    }

    let mut actions = view()
        .flex_row()
        .items_center()
        .flex_wrap()
        .gap(px(4.0))
        .child(ghost_btn(
            if cred.testing {
                locale.tr("Testing", "测试中", "測試中")
            } else {
                locale.tr("Test", "测试", "測試")
            },
            None,
            false,
            busy || cred.testing,
            24.0,
            theme,
            move || {
                b_test.send(ManagementCommand::TestProviderKey {
                    profile_id: pid_test.clone(),
                    credential_id: cid_test.clone(),
                });
            },
        ));

    if !cred.preferred {
        actions = actions.child(ghost_btn(
            locale.tr("Prefer", "设为首选", "設為首選"),
            None,
            false,
            busy,
            24.0,
            theme,
            move || {
                b_pref.send(ManagementCommand::PreferProviderKey {
                    profile_id: pid_pref.clone(),
                    credential_id: cid_pref.clone(),
                });
            },
        ));
    }

    actions = actions
        .child(ghost_btn(
            locale.tr("Replace", "替换", "替換"),
            None,
            replacing,
            busy,
            24.0,
            theme,
            move || {
                if local.key_replace_target.get_untracked().as_deref() == Some(cid_rep_btn.as_str())
                {
                    local.key_replace_target.set(None);
                } else {
                    local.key_replace_value.set(String::new());
                    local.key_replace_revealed.set(false);
                    local.key_replace_target.set(Some(cid_rep_btn.clone()));
                }
            },
        ))
        .child(ghost_btn(
            locale.tr("Scope & proxy", "范围与代理", "範圍與代理"),
            None,
            editing_scope,
            busy,
            24.0,
            theme,
            move || {
                if local.key_scope_target.get_untracked().as_deref() == Some(cid_scope_btn.as_str())
                {
                    local.key_scope_target.set(None);
                } else {
                    local.key_scope_json.set(scope_seed.clone());
                    local.key_scope_error.set(None);
                    local.key_scope_target.set(Some(cid_scope_btn.clone()));
                }
            },
        ))
        .child(ghost_btn(
            locale.tr("Limits", "限流", "限流"),
            None,
            editing_limits,
            busy,
            24.0,
            theme,
            move || {
                if local.key_limits_target.get_untracked().as_deref() == Some(cid_lim_btn.as_str())
                {
                    local.key_limits_target.set(None);
                } else {
                    local.key_limits_concurrency.set(conc_seed.clone());
                    local.key_limits_rpm.set(rpm_seed.clone());
                    local.key_limits_target.set(Some(cid_lim_btn.clone()));
                }
            },
        ))
        .child(toggle_switch(cred.enabled, busy, theme, move || {
            b_en.send(ManagementCommand::SetProviderKeyEnabled {
                profile_id: pid_en.clone(),
                credential_id: cid_en.clone(),
                enabled: next_en,
            });
        }))
        .child(icon_btn(
            icons::trash(),
            26.0,
            13.0,
            theme.danger,
            busy,
            theme,
            move || {
                if is_last_key {
                    confirm_modal.set(Some(ConfirmModalState::RemoveLastProviderKey {
                        profile_id: pid_rm.clone(),
                        credential_id: cid_rm.clone(),
                    }));
                } else {
                    b_rm.send(ManagementCommand::RemoveProviderKey {
                        profile_id: pid_rm.clone(),
                        credential_id: cid_rm.clone(),
                    });
                }
            },
        ));

    let mut card = tonal_tile(theme).p(px(12.0)).gap(px(8.0)).child(
        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .flex_wrap()
            .gap(px(8.0))
            .child(
                view()
                    .flex_col()
                    .gap(px(4.0))
                    .min_w(px(0.0))
                    .flex_1()
                    .child(meta_badges)
                    .child(secret_line),
            )
            .child(actions),
    );

    if let Some((msg, failed)) = &cred.test_result {
        card = card.child(
            text(msg.clone())
                .text_size(px(11.0))
                .text_color(if *failed { theme.danger } else { theme.success }),
        );
    }

    // Inline Replace Key form
    if replacing {
        let pid_s = cred.profile_id.clone();
        let cid_s = cred.id.clone();
        let b_s = bridge.clone();
        card = card.child(
            view()
                .w_full()
                .p(px(10.0))
                .rounded(px(8.0))
                .bg(theme.surface_card)
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(view().flex_1().min_w(px(0.0)).child(secret_field(
                    move || local.key_replace_value.get(),
                    locale.tr("New API key", "输入新的 API 密钥", "輸入新的 API 金鑰"),
                    local.key_replace_revealed,
                    true,
                    None,
                    theme,
                    move |v| local.key_replace_value.set(v),
                    None,
                )))
                .child(secondary_btn(
                    locale.tr("Cancel", "取消", "取消"),
                    None,
                    false,
                    true,
                    28.0,
                    theme,
                    move || local.key_replace_target.set(None),
                ))
                .child(dynamic(move || {
                    let b_s = b_s.clone();
                    let pid_s = pid_s.clone();
                    let cid_s = cid_s.clone();
                    primary_btn(
                        locale.tr("Save", "保存", "儲存"),
                        None,
                        busy || local.key_replace_value.get().trim().is_empty(),
                        28.0,
                        theme,
                        move || {
                            let secret = local.key_replace_value.get_untracked().trim().to_string();
                            local.key_replace_target.set(None);
                            local.key_replace_value.set(String::new());
                            if !secret.is_empty() {
                                b_s.send(ManagementCommand::ReplaceProviderKey {
                                    profile_id: pid_s.clone(),
                                    credential_id: cid_s.clone(),
                                    secret,
                                });
                            }
                        },
                    )
                    .into_element()
                })),
        );
    }

    // Inline Scope & Proxy JSON editor
    if editing_scope {
        let pid_sc = cred.profile_id.clone();
        let cid_sc = cred.id.clone();
        let b_sc = bridge.clone();

        let pid_tp = cred.profile_id.clone();
        let cid_tp = cred.id.clone();
        let b_tp = bridge.clone();

        let presets_bar = view()
            .flex_row()
            .items_center()
            .flex_wrap()
            .gap(px(6.0))
            .child(ghost_btn(
                locale.tr("System", "系统代理", "系統代理"),
                None,
                false,
                false,
                24.0,
                theme,
                move || {
                    let merged = merge_scope_proxy_url(&local.key_scope_json.get_untracked(), None);
                    local.key_scope_json.set(merged);
                    local.key_scope_error.set(None);
                },
            ))
            .child(ghost_btn(
                "Local 7890",
                None,
                false,
                false,
                24.0,
                theme,
                move || {
                    let merged = merge_scope_proxy_url(
                        &local.key_scope_json.get_untracked(),
                        Some("http://127.0.0.1:7890"),
                    );
                    local.key_scope_json.set(merged);
                    local.key_scope_error.set(None);
                },
            ))
            .child(ghost_btn(
                "Local 1080",
                None,
                false,
                false,
                24.0,
                theme,
                move || {
                    let merged = merge_scope_proxy_url(
                        &local.key_scope_json.get_untracked(),
                        Some("socks5://127.0.0.1:1080"),
                    );
                    local.key_scope_json.set(merged);
                    local.key_scope_error.set(None);
                },
            ));

        let mut scope_panel = view()
            .w_full()
            .p(px(10.0))
            .rounded(px(8.0))
            .bg(theme.surface_card)
            .flex_col()
            .gap(px(8.0))
            .child(presets_bar)
            .child(multiline_field(
                move || local.key_scope_json.get(),
                "{\n  \"proxyUrl\": \"http://127.0.0.1:7890\"\n}",
                true,
                72.0,
                true,
                theme,
                move |v| {
                    local.key_scope_json.set(v);
                    local.key_scope_error.set(None);
                },
            ));

        if let Some(err) = local.key_scope_error.get() {
            scope_panel = scope_panel.child(text(err).text_size(px(11.0)).text_color(theme.danger));
        }
        if let Some((msg, failed)) = &cred.proxy_test_result {
            scope_panel = scope_panel.child(
                text(msg.clone())
                    .text_size(px(11.0))
                    .text_color(if *failed { theme.danger } else { theme.success }),
            );
        }

        scope_panel = scope_panel.child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(secondary_btn(
                    if cred.proxy_testing {
                        locale.tr("Testing proxy", "测试代理中", "測試代理中")
                    } else {
                        locale.tr("Test saved proxy", "测试已保存代理", "測試已儲存代理")
                    },
                    None,
                    busy || cred.proxy_testing || !cred.proxy_url_configured,
                    true,
                    26.0,
                    theme,
                    move || {
                        b_tp.send(ManagementCommand::TestProviderKeyProxy {
                            profile_id: pid_tp.clone(),
                            credential_id: cid_tp.clone(),
                        });
                    },
                ))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(secondary_btn(
                            locale.tr("Cancel", "取消", "取消"),
                            None,
                            false,
                            true,
                            26.0,
                            theme,
                            move || {
                                local.key_scope_error.set(None);
                                local.key_scope_target.set(None);
                            },
                        ))
                        .child(primary_btn(
                            locale.tr("Save", "保存", "儲存"),
                            None,
                            busy,
                            26.0,
                            theme,
                            move || {
                                let json = local.key_scope_json.get_untracked();
                                if let Err(err) = validate_scope_proxy_json(&json, locale) {
                                    local.key_scope_error.set(Some(err));
                                    return;
                                }
                                local.key_scope_error.set(None);
                                b_sc.send(ManagementCommand::SaveProviderKeyScopeProxy {
                                    profile_id: pid_sc.clone(),
                                    credential_id: cid_sc.clone(),
                                    scope_proxy_json: json,
                                });
                                local.key_scope_target.set(None);
                            },
                        )),
                ),
        );

        card = card.child(scope_panel);
    }

    // Inline Limits editor (At once / Per minute)
    if editing_limits {
        let pid_lm = cred.profile_id.clone();
        let cid_lm = cred.id.clone();
        let b_lm = bridge;
        card = card.child(
            view()
                .w_full()
                .p(px(10.0))
                .rounded(px(8.0))
                .bg(theme.surface_card)
                .flex_col()
                .gap(px(8.0))
                .child(field_pair(
                    labeled_field(
                        locale.tr("At once (concurrency)", "最大并发", "最大並發"),
                        None,
                        text_field(
                            move || local.key_limits_concurrency.get(),
                            locale.tr("Unlimited", "不限制", "不限制"),
                            true,
                            false,
                            true,
                            None,
                            theme,
                            move |v| local.key_limits_concurrency.set(v),
                        ),
                        theme,
                    ),
                    labeled_field(
                        locale.tr(
                            "Per minute (RPM)",
                            "每分钟请求数 (RPM)",
                            "每分鐘請求數 (RPM)",
                        ),
                        None,
                        text_field(
                            move || local.key_limits_rpm.get(),
                            locale.tr("Unlimited", "不限制", "不限制"),
                            true,
                            false,
                            true,
                            None,
                            theme,
                            move |v| local.key_limits_rpm.set(v),
                        ),
                        theme,
                    ),
                ))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .justify_end()
                        .gap(px(6.0))
                        .child(secondary_btn(
                            locale.tr("Cancel", "取消", "取消"),
                            None,
                            false,
                            true,
                            26.0,
                            theme,
                            move || local.key_limits_target.set(None),
                        ))
                        .child(primary_btn(
                            locale.tr("Save", "保存", "儲存"),
                            None,
                            busy,
                            26.0,
                            theme,
                            move || {
                                let max_c = local
                                    .key_limits_concurrency
                                    .get_untracked()
                                    .trim()
                                    .parse::<u32>()
                                    .ok()
                                    .filter(|v| *v > 0);
                                let max_r = local
                                    .key_limits_rpm
                                    .get_untracked()
                                    .trim()
                                    .parse::<u32>()
                                    .ok()
                                    .filter(|v| *v > 0);
                                b_lm.send(ManagementCommand::SaveProviderKeyLimits {
                                    profile_id: pid_lm.clone(),
                                    credential_id: cid_lm.clone(),
                                    max_concurrency: max_c,
                                    max_rpm: max_r,
                                });
                                local.key_limits_target.set(None);
                            },
                        )),
                ),
        );
    }

    card.into_element()
}

// ── Tab 3: Models ────────────────────────────────────────────────────────────

fn render_models_tab(
    detail: &ProviderDetailView,
    busy: bool,
    local: ProvidersLocalState,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let query = local.model_search.get().trim().to_lowercase();
    let filter = local.model_filter.get();
    let editing_target = local.model_editor_target.get();

    let filtered: Vec<_> = detail
        .models
        .iter()
        .filter(|m| {
            let text_ok = query.is_empty()
                || m.id.to_lowercase().contains(&query)
                || m.display_name
                    .as_deref()
                    .is_some_and(|n| n.to_lowercase().contains(&query));
            let cat_ok = match filter.as_str() {
                "enabled" => m.enabled,
                "disabled" => !m.enabled,
                "reasoning" => m.reasoning == Some(true),
                "vision" => m.supports_image == Some(true),
                _ => true,
            };
            text_ok && cat_ok
        })
        .collect();

    let pid_fetch = detail.id.clone();
    let b_fetch = bridge.clone();
    let pid_all_on = detail.id.clone();
    let b_all_on = bridge.clone();
    let pid_all_off = detail.id.clone();
    let b_all_off = bridge.clone();

    let toolbar = view()
        .w_full()
        .flex_shrink_0()
        .flex_col()
        .gap(px(8.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .flex_wrap()
                .gap(px(8.0))
                .child(view().flex_1().min_w(px(180.0)).child(search_bar(
                    local.model_search,
                    locale.tr("Filter models", "筛选模型", "篩選模型"),
                    false,
                    30.0,
                    theme,
                    |_| {},
                )))
                .child(secondary_btn(
                    locale.tr("Fetch models", "拉取模型", "拉取模型"),
                    Some(icons::download()),
                    busy || detail.fetching_models,
                    true,
                    30.0,
                    theme,
                    move || {
                        b_fetch.send(ManagementCommand::FetchSharedProviderModels {
                            profile_id: pid_fetch.clone(),
                        });
                    },
                ))
                .child(ghost_btn(
                    locale.tr("Turn on all", "全部开启", "全部開啟"),
                    None,
                    false,
                    busy || detail.models.is_empty(),
                    28.0,
                    theme,
                    move || {
                        b_all_on.send(ManagementCommand::SetAllProviderModelsEnabled {
                            profile_id: pid_all_on.clone(),
                            enabled: true,
                        });
                    },
                ))
                .child(ghost_btn(
                    locale.tr("Turn off all", "全部关闭", "全部關閉"),
                    None,
                    false,
                    busy || detail.models.is_empty(),
                    28.0,
                    theme,
                    move || {
                        b_all_off.send(ManagementCommand::SetAllProviderModelsEnabled {
                            profile_id: pid_all_off.clone(),
                            enabled: false,
                        });
                    },
                )),
        )
        .child(filter_chip_bar(
            vec![
                FilterChipItem::new("all", locale.tr("All", "全部", "全部"))
                    .with_count(detail.models.len()),
                FilterChipItem::new("enabled", locale.tr("Enabled", "已启用", "已啟用")),
                FilterChipItem::new("disabled", locale.tr("Disabled", "已停用", "已停用")),
                FilterChipItem::new("reasoning", locale.tr("Reasoning", "推理", "推理")),
                FilterChipItem::new("vision", locale.tr("Vision", "视觉", "視覺")),
            ],
            &filter,
            theme,
            move |id| local.model_filter.set(id),
        ));

    // Independently scrollable model list (ZERO price/cost column!)
    let mut list = view().w_full().flex_col().gap(px(6.0));
    if filtered.is_empty() {
        list = list.child(
            tonal_tile(theme).p(px(16.0)).child(
                text(locale.tr(
                    "No models match the current filter.",
                    "当前筛选条件下没有模型。",
                    "目前篩選條件下沒有模型。",
                ))
                .text_size(px(12.0))
                .text_color(theme.fg_muted),
            ),
        );
    } else {
        for m in filtered {
            let is_editing = editing_target.as_deref() == Some(m.id.as_str());
            let m_open = m.clone();
            let pid_def = detail.id.clone();
            let mid_def = m.id.clone();
            let b_def = bridge.clone();

            let pid_en = detail.id.clone();
            let mid_en = m.id.clone();
            let next_en = !m.enabled;
            let b_en = bridge.clone();

            let mut badges = view().flex_row().items_center().flex_wrap().gap(px(4.0));
            badges = badges.child(muted_pill(
                wire_api_short_label(m.effective_wire_api),
                false,
                theme,
            ));
            if m.reasoning == Some(true) {
                badges = badges.child(status_badge(
                    locale.tr("Reasoning", "推理", "推理"),
                    theme.info,
                ));
            }
            if m.supports_image == Some(true) {
                badges = badges.child(status_badge(
                    locale.tr("Vision", "视觉", "視覺"),
                    theme.success,
                ));
            }
            if let Some(ctx) = m.context_tokens {
                badges = badges.child(muted_pill(format_compact_tokens(ctx), true, theme));
            }
            if !m.suggestions.is_empty() {
                badges = badges.child(status_badge(
                    locale.tr("Suggestion", "能力建议", "能力建議"),
                    theme.warning,
                ));
            }

            let row_bg = if is_editing {
                with_alpha(theme.primary, if theme.dark { 0.14 } else { 0.08 })
            } else {
                theme.surface_card
            };

            let pid_sug = detail.id.clone();
            let mid_sug = m.id.clone();
            let b_sug = bridge.clone();

            let row_header = view()
                .w_full()
                .px(px(12.0))
                .py(px(9.0))
                .rounded(px(10.0))
                .bg(row_bg)
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    button()
                        .on_press(move || {
                            if local.model_editor_target.get_untracked().as_deref()
                                == Some(m_open.id.as_str())
                            {
                                local.model_editor_target.set(None);
                            } else {
                                local.open_model_editor(&m_open);
                                b_sug.send(ManagementCommand::RequestProviderModelSuggestion {
                                    profile_id: pid_sug.clone(),
                                    model_id: mid_sug.clone(),
                                });
                            }
                        })
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    text(m.id.clone())
                                        .text_size(px(12.5))
                                        .font_family(SharedString::from("monospace"))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.fg)
                                        .truncate(),
                                )
                                .children(m.display_name.clone().filter(|n| n != &m.id).map(|n| {
                                    text(n)
                                        .text_size(px(11.5))
                                        .text_color(theme.fg_muted)
                                        .truncate()
                                })),
                        )
                        .child(badges),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .flex_shrink_0()
                        .child(icon_btn(
                            if m.is_default {
                                icons::star_filled()
                            } else {
                                icons::star()
                            },
                            26.0,
                            13.0,
                            if m.is_default {
                                theme.warning
                            } else {
                                theme.fg_muted
                            },
                            busy || m.is_default,
                            theme,
                            move || {
                                b_def.send(ManagementCommand::SetProviderDefaultModel {
                                    profile_id: pid_def.clone(),
                                    model_id: mid_def.clone(),
                                });
                            },
                        ))
                        .child(toggle_switch(m.enabled, busy, theme, move || {
                            b_en.send(ManagementCommand::SetProviderModelEnabled {
                                profile_id: pid_en.clone(),
                                model_id: mid_en.clone(),
                                enabled: next_en,
                            });
                        })),
                );

            let mut item_col = view().w_full().flex_col().gap(px(6.0)).child(row_header);
            if is_editing {
                item_col = item_col.child(render_inline_model_editor(
                    detail.id.clone(),
                    m,
                    busy,
                    local,
                    locale,
                    theme,
                    bridge.clone(),
                ));
            }
            list = list.child(item_col);
        }
    }

    // Bottom Add custom model ID row
    let pid_custom = detail.id.clone();
    let b_custom = bridge;
    let add_custom_row = view()
        .w_full()
        .flex_shrink_0()
        .p(px(10.0))
        .rounded(px(10.0))
        .bg(theme.surface_card)
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(view().flex_1().min_w(px(0.0)).child(text_field(
            move || local.model_custom_id.get(),
            locale.tr(
                "Add custom model ID",
                "添加自定义模型 ID",
                "新增自訂模型 ID",
            ),
            true,
            false,
            true,
            None,
            theme,
            move |v| local.model_custom_id.set(v),
        )))
        .child(dynamic(move || {
            let b_custom = b_custom.clone();
            let pid_custom = pid_custom.clone();
            primary_btn(
                locale.tr("Add model", "添加模型", "新增模型"),
                Some(icons::plus()),
                busy || local.model_custom_id.get().trim().is_empty(),
                32.0,
                theme,
                move || {
                    let id = local.model_custom_id.get_untracked().trim().to_string();
                    if id.is_empty() {
                        return;
                    }
                    local.model_custom_id.set(String::new());
                    b_custom.send(ManagementCommand::AddCustomProviderModel {
                        profile_id: pid_custom.clone(),
                        model_id: id,
                    });
                },
            )
            .into_element()
        }));

    view()
        .size_full()
        .flex_1()
        .min_h(px(0.0))
        .flex_col()
        .gap(px(10.0))
        .child(toolbar)
        .child(scroll().flex_1().min_h(px(0.0)).w_full().child(list))
        .child(add_custom_row)
        .into_element()
}

// ── Tab 4: Settings (Advanced) ───────────────────────────────────────────────

fn render_settings_tab(
    detail: &ProviderDetailView,
    busy: bool,
    local: ProvidersLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let form = local.provider_form;
    let form_sections = render_provider_form_sections(
        false,
        form,
        local,
        false,
        locale,
        theme,
        bridge.clone(),
        None,
    );

    let seed_discard = detail.form_seed.clone();
    let pid_save = detail.id.clone();
    let b_save = bridge.clone();

    let form_err = local
        .provider_form_error
        .get()
        .map(|msg| callout_banner(icons::alert_triangle(), msg, theme.danger, None, theme));

    let form_actions = view()
        .w_full()
        .flex_row()
        .justify_end()
        .gap(px(8.0))
        .child(secondary_btn(
            locale.tr("Discard changes", "放弃修改", "放棄修改"),
            None,
            busy,
            true,
            30.0,
            theme,
            move || {
                form.load_seed(&seed_discard);
                local.provider_form_error.set(None);
            },
        ))
        .child(primary_btn(
            locale.tr("Save", "保存", "儲存"),
            None,
            busy,
            30.0,
            theme,
            move || match build_provider_form_submit(Some(pid_save.clone()), form, local, locale) {
                Ok(submit) => {
                    local.provider_form_error.set(None);
                    b_save.send(ManagementCommand::SaveProviderForm(Box::new(submit)));
                }
                Err(err) => local.provider_form_error.set(Some(err)),
            },
        ));

    // ── Behaviour immediate controls ─────────────────────────────────────
    let auth_modes = ["auto", "x-api-key", "bearer", "both"];
    let auth_idx = auth_modes
        .iter()
        .position(|m| *m == detail.auth_header_mode.as_str())
        .unwrap_or(0);
    let pid_auth = detail.id.clone();
    let b_auth = bridge.clone();

    let ua_modes = ["", "pass_through", "default"];
    let ua_idx = ua_modes
        .iter()
        .position(|m| *m == detail.user_agent_mode.as_str())
        .unwrap_or(0);
    let pid_ua = detail.id.clone();
    let b_ua = bridge.clone();

    let pid_rg = detail.id.clone();
    let next_rg = !detail.route_groups_only;
    let b_rg = bridge.clone();

    let pid_pre = detail.id.clone();
    let next_pre = !detail.preselect_fetched_models;
    let b_pre = bridge.clone();

    let pid_tls = detail.id.clone();
    let next_tls = !detail.allow_insecure_tls;
    let tls_locked = detail.allow_insecure_tls_locked;
    let b_tls = bridge.clone();

    let behaviour_card = section_card(
        Some(locale.tr("Behaviour", "请求行为", "請求行為")),
        Some(locale.tr(
            "These controls take effect immediately.",
            "以下开关即时生效。",
            "以下開關即時生效。",
        )),
        None,
        vec![
            behaviour_row(
                locale.tr("Auth header", "认证请求头", "驗證標頭"),
                None,
                segmented_control(
                    vec![
                        SegmentItem::text("Auto"),
                        SegmentItem::text("x-api-key"),
                        SegmentItem::text("Bearer"),
                        SegmentItem::text("Both"),
                    ],
                    auth_idx,
                    true,
                    26.0,
                    busy,
                    theme,
                    move |idx| {
                        let mode = auth_modes.get(idx).copied().unwrap_or("auto");
                        b_auth.send(ManagementCommand::PatchProviderBehaviour {
                            profile_id: pid_auth.clone(),
                            patch: ProviderBehaviourPatch::AuthHeaderMode(mode.to_string()),
                        });
                    },
                ),
                theme,
            ),
            behaviour_row(
                "User-Agent",
                None,
                segmented_control(
                    vec![
                        SegmentItem::text(locale.tr("Follow global", "跟随全局", "跟隨全域")),
                        SegmentItem::text(locale.tr(
                            "Agent CLI",
                            "Agent CLI 原生",
                            "Agent CLI 原生",
                        )),
                        SegmentItem::text(locale.tr("Vibex", "Vibex 网关", "Vibex 閘道")),
                    ],
                    ua_idx,
                    true,
                    26.0,
                    busy,
                    theme,
                    move |idx| {
                        let mode = ua_modes.get(idx).copied().unwrap_or("");
                        b_ua.send(ManagementCommand::PatchProviderBehaviour {
                            profile_id: pid_ua.clone(),
                            patch: ProviderBehaviourPatch::UserAgentMode(mode.to_string()),
                        });
                    },
                ),
                theme,
            ),
            behaviour_row(
                locale.tr("Route groups only", "仅用于路由组", "僅用於路由組"),
                Some(locale.tr(
                    "Use this Provider strictly inside Route groups.",
                    "仅在路由组中调用此供应商。",
                    "僅在路由組中呼叫此供應商。",
                )),
                toggle_switch(detail.route_groups_only, busy, theme, move || {
                    b_rg.send(ManagementCommand::PatchProviderBehaviour {
                        profile_id: pid_rg.clone(),
                        patch: ProviderBehaviourPatch::RouteGroupsOnly(next_rg),
                    });
                }),
                theme,
            ),
            behaviour_row(
                locale.tr(
                    "Pre-select fetched models",
                    "自动预选拉取到的模型",
                    "自動預選拉取到的模型",
                ),
                None,
                toggle_switch(detail.preselect_fetched_models, busy, theme, move || {
                    b_pre.send(ManagementCommand::PatchProviderBehaviour {
                        profile_id: pid_pre.clone(),
                        patch: ProviderBehaviourPatch::PreselectFetchedModels(next_pre),
                    });
                }),
                theme,
            ),
            behaviour_row(
                locale.tr(
                    "Allow self-signed TLS",
                    "允许自签名 TLS 证书",
                    "允許自簽署 TLS 憑證",
                ),
                Some(if tls_locked {
                    locale.tr(
                        "Locked off for catalogued cloud Providers.",
                        "目录中的云端官方供应商已锁定禁用此项。",
                        "目錄中的雲端官方供應商已鎖定停用此項。",
                    )
                } else {
                    locale.tr(
                        "Only enable for trusted local or private endpoints.",
                        "仅对可信的本地或私网端点开启。",
                        "僅對可信的本機或私網端點開啟。",
                    )
                }),
                toggle_switch(
                    !tls_locked && detail.allow_insecure_tls,
                    busy || tls_locked,
                    theme,
                    move || {
                        if !tls_locked {
                            b_tls.send(ManagementCommand::PatchProviderBehaviour {
                                profile_id: pid_tls.clone(),
                                patch: ProviderBehaviourPatch::AllowInsecureTls(next_tls),
                            });
                        }
                    },
                ),
                theme,
            ),
        ],
        theme,
    );

    // ── Request body (extra_body) ────────────────────────────────────────
    let extra_rows = local.provider_extra_body.get();
    let mut eb_col = view().w_full().p(px(10.0)).flex_col().gap(px(8.0));
    for (idx, row) in extra_rows.iter().enumerate() {
        let key_val = row.key.clone();
        let val_json = row.value_json.clone();
        eb_col = eb_col.child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(view().w(px(170.0)).flex_shrink_0().child(text_field(
                    key_val,
                    "key",
                    true,
                    false,
                    true,
                    None,
                    theme,
                    move |v| {
                        let mut next = local.provider_extra_body.get_untracked();
                        if let Some(entry) = next.get_mut(idx) {
                            entry.key = v;
                            local.provider_extra_body.set(next);
                        }
                    },
                )))
                .child(view().flex_1().min_w(px(0.0)).child(text_field(
                    val_json,
                    "true / 0.7 / {\"a\":1}",
                    true,
                    false,
                    true,
                    None,
                    theme,
                    move |v| {
                        let mut next = local.provider_extra_body.get_untracked();
                        if let Some(entry) = next.get_mut(idx) {
                            entry.value_json = v;
                            local.provider_extra_body.set(next);
                        }
                    },
                )))
                .child(icon_btn(
                    icons::trash(),
                    28.0,
                    13.0,
                    theme.fg_muted,
                    busy,
                    theme,
                    move || {
                        let mut next = local.provider_extra_body.get_untracked();
                        if idx < next.len() {
                            next.remove(idx);
                            local.provider_extra_body.set(next);
                        }
                    },
                )),
        );
    }

    let pid_eb = detail.id.clone();
    let b_eb = bridge.clone();
    eb_col = eb_col.child(
        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .child(ghost_btn(
                locale.tr("Add field", "添加字段", "新增欄位"),
                Some(icons::plus()),
                false,
                busy,
                26.0,
                theme,
                move || {
                    let mut next = local.provider_extra_body.get_untracked();
                    next.push(ProviderExtraBodyRow {
                        key: String::new(),
                        value_json: String::new(),
                    });
                    local.provider_extra_body.set(next);
                },
            ))
            .child(secondary_btn(
                locale.tr("Save request body", "保存请求体", "儲存請求體"),
                None,
                busy,
                true,
                28.0,
                theme,
                move || {
                    let rows = local.provider_extra_body.get_untracked();
                    b_eb.send(ManagementCommand::SaveProviderExtraBody {
                        profile_id: pid_eb.clone(),
                        rows,
                    });
                },
            )),
    );

    let extra_body_card = section_card(
        Some(locale.tr("Request body", "额外请求体字段", "額外請求體欄位")),
        Some(locale.tr(
            "Extra top-level JSON fields merged into upstream requests.",
            "合并进上游请求的额外顶层 JSON 字段。",
            "合併進上游請求的額外頂層 JSON 欄位。",
        )),
        None,
        vec![eb_col.into_element()],
        theme,
    );

    // ── Endpoint Latency Probes + Use fastest ────────────────────────────
    let pid_probe = detail.id.clone();
    let b_probe = bridge.clone();
    let fastest_url = detail
        .endpoint_probes
        .iter()
        .filter(|p| p.ok && p.latency_ms.is_some())
        .min_by_key(|p| p.latency_ms.unwrap_or(u64::MAX))
        .filter(|p| !p.is_current)
        .map(|p| p.url.clone());

    let mut probe_actions = view().flex_row().items_center().gap(px(6.0));
    if let Some(fast_url) = fastest_url {
        let pid_fast = detail.id.clone();
        let b_fast = bridge.clone();
        probe_actions = probe_actions.child(primary_btn(
            locale.tr("Use fastest", "切换至最快端点", "切換至最快端點"),
            None,
            busy,
            26.0,
            theme,
            move || {
                b_fast.send(ManagementCommand::AdoptFastestProviderEndpoint {
                    profile_id: pid_fast.clone(),
                    url: fast_url.clone(),
                });
            },
        ));
    }
    probe_actions = probe_actions.child(secondary_btn(
        if detail.probing_endpoints {
            locale.tr("Probing", "探测中", "探測中")
        } else {
            locale.tr("Probe endpoints", "探测端点延迟", "探測端點延遲")
        },
        Some(icons::activity()),
        busy || detail.probing_endpoints,
        true,
        26.0,
        theme,
        move || {
            b_probe.send(ManagementCommand::ProbeProviderEndpoints {
                profile_id: pid_probe.clone(),
            });
        },
    ));

    let probe_rows: Vec<AnyElement> = if detail.endpoint_probes.is_empty() {
        vec![
            view()
                .p(px(10.0))
                .child(
                    text(locale.tr(
                        "Run a latency probe to compare candidate endpoints.",
                        "点击探测以对比各候选端点的响应延迟。",
                        "點擊探測以對比各候選端點的回應延遲。",
                    ))
                    .text_size(px(12.0))
                    .text_color(theme.fg_muted),
                )
                .into_element(),
        ]
    } else {
        detail
            .endpoint_probes
            .iter()
            .map(|pr| {
                let tone = if pr.ok { theme.success } else { theme.danger };
                let lat = pr
                    .latency_ms
                    .map(|ms| format!("{ms} ms"))
                    .unwrap_or_else(|| "—".to_string());
                tonal_tile(theme)
                    .px(px(10.0))
                    .py(px(8.0))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .min_w(px(0.0))
                            .flex_1()
                            .child(
                                text(pr.url.clone())
                                    .text_size(px(11.5))
                                    .font_family(SharedString::from("monospace"))
                                    .text_color(theme.fg)
                                    .truncate(),
                            )
                            .children(pr.is_current.then(|| {
                                status_badge(locale.tr("Current", "当前", "目前"), theme.primary)
                            })),
                    )
                    .child(status_badge(lat, tone))
                    .into_element()
            })
            .collect()
    };

    let probes_card = section_card(
        Some(locale.tr("Endpoint latency", "端点延迟探测", "端點延遲探測")),
        None,
        Some(probe_actions.into_element()),
        probe_rows,
        theme,
    );

    // ── Advanced Overrides JSON (timeouts / aliases) ─────────────────────
    let pid_ov = detail.id.clone();
    let b_ov = bridge;
    let ov_body = view()
        .w_full()
        .p(px(10.0))
        .flex_col()
        .gap(px(8.0))
        .child(multiline_field(
            move || local.provider_overrides_json.get(),
            "{\n  \"connectTimeoutMs\": 10000,\n  \"modelAliases\": {}\n}",
            true,
            88.0,
            true,
            theme,
            move |v| {
                local.provider_overrides_json.set(v);
                local.provider_overrides_error.set(None);
            },
        ))
        .children(
            local
                .provider_overrides_error
                .get()
                .map(|err| text(err).text_size(px(11.0)).text_color(theme.danger)),
        )
        .child(
            view()
                .w_full()
                .flex_row()
                .justify_end()
                .child(secondary_btn(
                    locale.tr("Save overrides", "保存高级覆盖", "儲存進階覆寫"),
                    None,
                    busy,
                    true,
                    28.0,
                    theme,
                    move || {
                        let json = local.provider_overrides_json.get_untracked();
                        if let Err(err) = validate_overrides_json(&json, locale) {
                            local.provider_overrides_error.set(Some(err));
                            return;
                        }
                        local.provider_overrides_error.set(None);
                        b_ov.send(ManagementCommand::SaveProviderOverridesJson {
                            profile_id: pid_ov.clone(),
                            overrides_json: json,
                        });
                    },
                )),
        )
        .into_element();

    let overrides_card = section_card(
        Some(locale.tr("Advanced overrides JSON", "高级覆盖 JSON", "進階覆寫 JSON")),
        Some(locale.tr(
            "Custom timeout overrides and model aliases.",
            "自定义超时参数与模型别名映射。",
            "自訂逾時參數與模型別名對應。",
        )),
        None,
        vec![ov_body],
        theme,
    );

    // ── Danger Zone (ONLY place Delete Shared Provider lives!) ───────────
    let pid_del = detail.id.clone();
    let pname_del = detail.display_name.clone();
    let danger_card = section_card(
        Some(locale.tr("Danger zone", "危险操作", "危險操作")),
        None,
        None,
        vec![
            view()
                .w_full()
                .p(px(12.0))
                .rounded(px(9.0))
                .bg(theme.tinted_surface(theme.danger))
                .flex_row()
                .items_center()
                .justify_between()
                .flex_wrap()
                .gap(px(12.0))
                .child(
                    view()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            text(locale.tr(
                                "Delete this Provider",
                                "删除此供应商",
                                "刪除此供應商",
                            ))
                            .text_size(px(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.danger),
                        )
                        .child(
                            text(locale.tr(
                                "Permanently deletes this Provider, its keys, and its model entries.",
                                "永久删除此供应商、其密钥池以及已配置的模型。",
                                "永久刪除此供應商、其金鑰池以及已設定的模型。",
                            ))
                            .text_size(px(11.5))
                            .text_color(theme.fg_secondary),
                        ),
                )
                .child(danger_btn(
                    locale.tr("Delete Provider", "删除供应商", "刪除供應商"),
                    Some(icons::trash()),
                    true,
                    busy,
                    30.0,
                    theme,
                    move || {
                        confirm_modal.set(Some(ConfirmModalState::DeleteSharedProvider {
                            profile_id: pid_del.clone(),
                            name: pname_del.clone(),
                        }));
                    },
                ))
                .into_element(),
        ],
        theme,
    );

    let mut stack = view().w_full().flex_col().gap(px(14.0));
    for sec in form_sections {
        stack = stack.child(sec);
    }
    stack
        .children(form_err)
        .child(form_actions)
        .child(behaviour_card)
        .child(extra_body_card)
        .child(probes_card)
        .child(overrides_card)
        .child(danger_card)
        .into_element()
}

fn behaviour_row(
    title: &'static str,
    desc: Option<&'static str>,
    control: AnyElement,
    theme: NshTheme,
) -> AnyElement {
    let mut left = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_col()
        .gap(px(2.0))
        .child(
            text(title)
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg),
        );
    if let Some(d) = desc {
        left = left.child(text(d).text_size(px(11.0)).text_color(theme.fg_muted));
    }
    view()
        .w_full()
        .px(px(12.0))
        .py(px(9.0))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(14.0))
        .child(left)
        .child(control)
        .into_element()
}

/// Merge a `"proxyUrl"` setting into an existing scope & proxy JSON string
/// while preserving any configured `"models"` or other keys.
pub(crate) fn merge_scope_proxy_url(existing: &str, proxy_url: Option<&str>) -> String {
    let mut map = serde_json::from_str::<serde_json::Value>(existing.trim())
        .ok()
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    // Remove legacy snake_case key if present so we always emit canonical camelCase.
    map.remove("proxy_url");
    match proxy_url.map(str::trim).filter(|s| !s.is_empty()) {
        Some(url) => {
            map.insert(
                "proxyUrl".to_string(),
                serde_json::Value::String(url.to_string()),
            );
        }
        None => {
            map.remove("proxyUrl");
        }
    }
    if map.is_empty() {
        "{}".to_string()
    } else {
        serde_json::to_string_pretty(&serde_json::Value::Object(map))
            .unwrap_or_else(|_| "{}".to_string())
    }
}

pub(crate) fn validate_scope_proxy_json(raw: &str, locale: NshLocale) -> Result<(), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    let val: serde_json::Value = serde_json::from_str(trimmed).map_err(|err| {
        locale.tr_fmt(
            "Invalid JSON: {err}",
            "JSON 格式无效：{err}",
            "JSON 格式無效：{err}",
            &[("err", err.to_string())],
        )
    })?;
    if !val.is_object() {
        return Err(locale
            .tr(
                "Scope & proxy configuration must be a JSON object.",
                "作用域与代理配置必须是 JSON 对象。",
                "作用域與代理設定必須是 JSON 物件。",
            )
            .to_string());
    }
    Ok(())
}

pub(crate) fn validate_overrides_json(raw: &str, locale: NshLocale) -> Result<(), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    let val: serde_json::Value = serde_json::from_str(trimmed).map_err(|err| {
        locale.tr_fmt(
            "Invalid JSON: {err}",
            "JSON 格式无效：{err}",
            "JSON 格式無效：{err}",
            &[("err", err.to_string())],
        )
    })?;
    if !val.is_object() {
        return Err(locale
            .tr(
                "Overrides must be a JSON object.",
                "高级覆盖必须是 JSON 对象。",
                "進階覆寫必須是 JSON 物件。",
            )
            .to_string());
    }
    Ok(())
}
