//! Two-step Add Provider flow inside the 1160px centered workbench stage:
//! - Step 1: Preset Gallery (multi-select Vendors / Relays / Local + Templates,
//!   Custom tile, Import configuration, user-template delete & restore).
//! - Step 2: Connection & Models form (Preset banner, Region selector, unified
//!   `ProviderForm`, 550ms debounced auto-fetch models, sticky footer).

use std::sync::Arc;
use std::time::Duration;

use nsh_base::button;
use nsh_core::prelude::*;
use vibex_nsh_ui::{
    NshLocale, NshTheme, accent_cta_btn, callout_banner, centered_stage, ghost_btn, icon_btn,
    icons, muted_pill, search_bar, secondary_btn, status_badge, tonal_card, with_alpha,
};

use crate::{
    bridge::{
        ManagementBridge, ManagementCommand, ManagementSnapshot, PresetCategoryKind,
        ProviderFormSeed, ProviderPresetView, preset_matches_search,
    },
    overlays::ConfirmModalState,
    providers::{
        ProvidersLocalState,
        provider_form::{build_provider_form_submit, render_provider_form_sections},
        ws_bare_provider_mark,
    },
    shared::PROVIDERS_STAGE_MAX_WIDTH,
};

pub fn render_create_provider(
    snap: ManagementSnapshot,
    local: ProvidersLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    if local.create_step_two.get() {
        render_step_two(snap, local, theme, bridge)
    } else {
        render_step_one(snap, local, confirm_modal, theme, bridge)
    }
}

fn category_label(cat: PresetCategoryKind, locale: NshLocale) -> &'static str {
    match cat {
        PresetCategoryKind::Vendor => locale.tr("Vendors", "模型厂商", "模型廠商"),
        PresetCategoryKind::Relay => locale.tr("Relays", "中转与聚合", "中轉與聚合"),
        PresetCategoryKind::Local => locale.tr("Local", "本地运行", "本機執行"),
        PresetCategoryKind::UserDefined => locale.tr("Templates", "自定义模板", "自訂範本"),
    }
}

fn apply_preset_to_form(preset: &ProviderPresetView, local: ProvidersLocalState) {
    let seed = ProviderFormSeed {
        preset_id: Some(preset.id.clone()),
        preset_display_name: Some(preset.display_name.clone()),
        region_id: None,
        display_name: preset.display_name.clone(),
        category: match preset.category {
            PresetCategoryKind::Vendor => "vendor",
            PresetCategoryKind::Relay => "relay",
            PresetCategoryKind::Local => "local",
            PresetCategoryKind::UserDefined => "",
        }
        .to_string(),
        note: preset.plan_note.clone().unwrap_or_default(),
        website: preset.website.clone().unwrap_or_default(),
        wire_api: preset.wire_api,
        no_key: preset.no_key,
        signup_url: preset.signup_url.clone(),
        base_url: preset.base_url.clone(),
        protocol_urls: preset.endpoints.clone(),
        models_url: preset.models_url.clone().unwrap_or_default(),
        login_url: preset.signup_url.clone().unwrap_or_default(),
        proxy_url: String::new(),
        direct_connect: false,
        proxy_service: String::new(),
        headers_json: String::new(),
        catalog_id: preset.catalog_id.clone().unwrap_or_default(),
        icon: preset
            .icon
            .clone()
            .unwrap_or_else(|| preset.brand_identity.clone()),
        route_groups_only: false,
        create_models: preset.models.clone(),
        create_default_model: preset
            .default_model
            .clone()
            .or_else(|| preset.models.first().cloned())
            .unwrap_or_default(),
    };
    local.create_form.load_seed(&seed);
    local.create_api_key.set(String::new());
    local.create_api_key_revealed.set(false);
    local.create_models.set(seed.create_models);
    local.create_default_model.set(seed.create_default_model);
    local.create_form_error.set(None);
    local.create_step_two.set(true);
}

fn render_step_one(
    snap: ManagementSnapshot,
    local: ProvidersLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let p = snap.providers_section.clone();
    let query = local.preset_search.get();
    let active_cats = local.preset_categories.get();
    let has_user_presets = p.presets.iter().any(|pr| pr.is_user_defined);

    let header = view()
        .w_full()
        .flex_shrink_0()
        .bg(theme.canvas_bg)
        .border_b_1()
        .border_color(theme.divider_border)
        .child(centered_stage(
            PROVIDERS_STAGE_MAX_WIDTH,
            24.0,
            view()
                .w_full()
                .pt(px(20.0))
                .pb(px(14.0))
                .flex_col()
                .gap(px(4.0))
                .child(
                    text(locale.tr("New Provider", "新建供应商", "新增供應商"))
                        .text_size(px(18.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg),
                )
                .child(
                    text(locale.tr(
                        "Pick a preset to fill endpoints and defaults, start from Custom, or import existing configuration.",
                        "选择一个预设以自动填入地址与默认模型，也可以从自定义开始或导入已有配置。",
                        "選擇一個預設以自動填入位址與預設模型，也可以從自訂開始或匯入既有設定。",
                    ))
                    .text_size(px(12.0))
                    .text_color(theme.fg_muted),
                ),
        ));

    // Search + multi-select category chips (Vendors / Relays / Local [+ Templates])
    let mut cat_list = vec![
        PresetCategoryKind::Vendor,
        PresetCategoryKind::Relay,
        PresetCategoryKind::Local,
    ];
    if has_user_presets {
        cat_list.push(PresetCategoryKind::UserDefined);
    }

    let mut chips_row = view().flex_row().items_center().flex_wrap().gap(px(6.0));
    for cat in cat_list {
        let selected = active_cats.contains(&cat);
        let bg = if selected {
            with_alpha(theme.primary, if theme.dark { 0.22 } else { 0.14 })
        } else {
            theme.surface_card
        };
        let fg = if selected {
            theme.primary
        } else {
            theme.fg_secondary
        };
        chips_row = chips_row.child(
            button()
                .on_press(move || {
                    let mut next = local.preset_categories.get_untracked();
                    if next.contains(&cat) {
                        if next.len() > 1 {
                            next.remove(&cat);
                        }
                    } else {
                        next.insert(cat);
                    }
                    local.preset_categories.set(next);
                })
                .h(px(28.0))
                .px(px(10.0))
                .rounded_full()
                .bg(bg)
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .children(selected.then(|| svg(icons::check()).size(px(11.0)).text_color(fg)))
                .child(
                    text(category_label(cat, locale))
                        .text_size(px(11.5))
                        .font_weight(if selected {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(fg),
                ),
        );
    }

    let restore_btn = (p.dismissed_user_presets_count > 0).then(|| {
        let b_res = bridge.clone();
        ghost_btn(
            locale.tr(
                "Restore removed templates",
                "恢复已移除模板",
                "還原已移除範本",
            ),
            Some(icons::rotate_ccw()),
            false,
            false,
            28.0,
            theme,
            move || b_res.send(ManagementCommand::RestoreDismissedPresets),
        )
    });

    let toolbar = view()
        .w_full()
        .flex_col()
        .gap(px(10.0))
        .child(search_bar(
            local.preset_search,
            locale.tr(
                "Search presets by name, host, or model",
                "按名称、域名或模型搜索预设",
                "依名稱、網域或模型搜尋預設",
            ),
            false,
            34.0,
            theme,
            |_| {},
        ))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .flex_wrap()
                .gap(px(8.0))
                .child(chips_row)
                .children(restore_btn),
        );

    // Quick-start tiles: Custom + Import configuration
    let b_imp = bridge.clone();
    let quick_row = view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .gap(px(10.0))
        .child(quick_action_tile(
            icons::sliders(),
            locale.tr("Custom", "自定义供应商", "自訂供應商"),
            locale.tr(
                "Enter your own API address, protocol, and model list.",
                "手动填写 API 地址、协议类型与模型列表。",
                "手動填寫 API 位址、協定類型與模型清單。",
            ),
            theme,
            move || {
                local.create_form.load_seed(&ProviderFormSeed::default());
                local.create_api_key.set(String::new());
                local.create_models.set(Vec::new());
                local.create_default_model.set(String::new());
                local.create_form_error.set(None);
                local.create_step_two.set(true);
            },
        ))
        .child(quick_action_tile(
            icons::import(),
            locale.tr("Import configuration", "导入已有配置", "匯入既有設定"),
            locale.tr(
                "Detect existing API keys and endpoints from installed CLI tools.",
                "从本机已安装的 CLI 工具中扫描现有密钥与配置。",
                "從本機已安裝的 CLI 工具中掃描現有金鑰與設定。",
            ),
            theme,
            move || b_imp.send(ManagementCommand::ImportSharedProviders),
        ));

    // Filtered presets in equal-width 3-column rows
    let filtered: Vec<&ProviderPresetView> = p
        .presets
        .iter()
        .filter(|pr| {
            let cat_ok =
                active_cats.contains(&pr.category) || (pr.is_user_defined && !has_user_presets);
            cat_ok && preset_matches_search(pr, &query)
        })
        .collect();

    let mut grid = view().w_full().flex_col().gap(px(10.0));
    if filtered.is_empty() {
        grid = grid.child(
            tonal_card(theme).p(px(20.0)).child(
                text(locale.tr(
                    "No presets match your search.",
                    "没有匹配的预设。",
                    "沒有符合的預設。",
                ))
                .text_size(px(12.5))
                .text_color(theme.fg_muted),
            ),
        );
    } else {
        for chunk in filtered.chunks(3) {
            let mut row = view().w_full().flex_row().gap(px(10.0));
            for preset in chunk {
                row = row.child(render_preset_tile(
                    preset,
                    local,
                    confirm_modal,
                    locale,
                    theme,
                ));
            }
            for _ in chunk.len()..3 {
                row = row.child(view().flex_1().min_w(px(0.0)));
            }
            grid = grid.child(row);
        }
    }

    let b_cancel = bridge;
    let footer = view()
        .w_full()
        .flex_shrink_0()
        .bg(theme.card_surface)
        .border_t_1()
        .border_color(theme.divider_border)
        .child(centered_stage(
            PROVIDERS_STAGE_MAX_WIDTH,
            24.0,
            view()
                .w_full()
                .py(px(12.0))
                .flex_row()
                .items_center()
                .justify_end()
                .gap(px(8.0))
                .child(secondary_btn(
                    locale.tr("Cancel", "取消", "取消"),
                    None,
                    false,
                    true,
                    30.0,
                    theme,
                    move || b_cancel.send(ManagementCommand::CancelCreateProviderPage),
                )),
        ));

    view()
        .size_full()
        .flex_col()
        .min_h(px(0.0))
        .min_w(px(0.0))
        .bg(theme.canvas_bg)
        .child(header)
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .child(centered_stage(
                    PROVIDERS_STAGE_MAX_WIDTH,
                    24.0,
                    view()
                        .w_full()
                        .pt(px(16.0))
                        .pb(px(24.0))
                        .flex_col()
                        .gap(px(14.0))
                        .child(toolbar)
                        .child(quick_row)
                        .child(grid),
                )),
        )
        .child(footer)
        .into_element()
}

fn quick_action_tile(
    icon: nsh_core::element::ImageSrc,
    title: &'static str,
    subtitle: &'static str,
    theme: NshTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let hover = theme.card_hover_bg;
    let hover_border = theme.card_hover_border;
    button()
        .on_press(on_press)
        .flex_1()
        .min_w(px(220.0))
        .p(px(14.0))
        .rounded(px(12.0))
        .bg(theme.card_surface)
        .border_1()
        .border_color(theme.card_border)
        .flex_row()
        .items_center()
        .gap(px(12.0))
        .transition_colors()
        .duration(110.0)
        .ease_out()
        .hover(move |s| s.bg(hover).border_color(hover_border))
        .child(
            view()
                .size(px(34.0))
                .rounded(px(9.0))
                .bg(theme.tile_surface)
                .border_1()
                .border_color(theme.tile_border)
                .flex_shrink_0()
                .flex_row()
                .items_center()
                .justify_center()
                .child(svg(icon).size(px(16.0)).text_color(theme.primary)),
        )
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_col()
                .gap(px(2.0))
                .child(
                    text(title)
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg)
                        .truncate(),
                )
                .child(
                    text(subtitle)
                        .text_size(px(11.0))
                        .text_color(theme.fg_muted)
                        .truncate(),
                ),
        )
        .into_element()
}

fn render_preset_tile(
    preset: &ProviderPresetView,
    local: ProvidersLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    locale: NshLocale,
    theme: NshTheme,
) -> AnyElement {
    let hover = theme.card_hover_bg;
    let hover_border = theme.card_hover_border;
    let preset_click = preset.clone();

    // Spec (provider-workbench.md): each source tile carries one derived badge
    // (Template / Plan / Region / Local / Official) instead of stacking chips.
    let mut badges = view().flex_row().items_center().flex_wrap().gap(px(4.0));
    if preset.is_user_defined {
        badges = badges.child(status_badge(
            locale.tr("Template", "模板", "範本"),
            theme.info,
        ));
    } else if preset.plan_note.is_some() {
        badges = badges.child(muted_pill(locale.tr("Plan", "套餐", "方案"), false, theme));
    } else if !preset.regions.is_empty() {
        badges = badges.child(muted_pill(
            locale.tr("Region", "多区域", "多區域"),
            false,
            theme,
        ));
    } else if preset.category == PresetCategoryKind::Local || preset.no_key {
        badges = badges.child(status_badge(
            locale.tr("Local", "本地", "本機"),
            theme.success,
        ));
    } else {
        badges = badges.child(muted_pill(
            locale.tr("Official", "官方", "官方"),
            false,
            theme,
        ));
    }

    let delete_btn = preset.is_user_defined.then(|| {
        let pid = preset.id.clone();
        let pname = preset.display_name.clone();
        icon_btn(
            icons::trash(),
            24.0,
            12.0,
            theme.fg_muted,
            false,
            theme,
            move || {
                confirm_modal.set(Some(ConfirmModalState::DismissUserPreset {
                    preset_id: pid.clone(),
                    name: pname.clone(),
                }));
            },
        )
    });

    let subline = preset
        .plan_note
        .clone()
        .or_else(|| preset.website.clone())
        .unwrap_or_else(|| preset.base_url.clone());

    view()
        .flex_1()
        .min_w(px(0.0))
        .rounded(px(12.0))
        .bg(theme.card_surface)
        .border_1()
        .border_color(theme.card_border)
        .transition_colors()
        .duration(110.0)
        .ease_out()
        .hover(move |s| s.bg(hover).border_color(hover_border))
        .flex_col()
        .overflow_hidden()
        .child(
            view()
                .w_full()
                .flex_row()
                .items_start()
                .justify_between()
                .gap(px(4.0))
                .p(px(12.0))
                .child(
                    button()
                        .on_press(move || apply_preset_to_form(&preset_click, local))
                        .flex_1()
                        .min_w(px(0.0))
                        .rounded(px(8.0))
                        .p(px(2.0))
                        .flex_col()
                        .gap(px(8.0))
                        .child(
                            view()
                                .w_full()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .child(ws_bare_provider_mark(&preset.brand_identity, 20.0, theme))
                                .child(
                                    text(preset.display_name.clone())
                                        .text_size(px(13.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.fg)
                                        .truncate(),
                                ),
                        )
                        .child(
                            text(subline)
                                .text_size(px(11.0))
                                .text_color(theme.fg_muted)
                                .truncate(),
                        )
                        .child(badges),
                )
                .children(delete_btn),
        )
        .into_element()
}

fn render_step_two(
    snap: ManagementSnapshot,
    local: ProvidersLocalState,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let p = snap.providers_section.clone();
    let form = local.create_form;

    let active_preset = form
        .preset_id
        .get()
        .and_then(|id| p.presets.iter().find(|pr| pr.id == id))
        .cloned();

    // Debounced auto-fetch models trigger (~550ms) when base_url is non-empty
    // and (no_key or api_key non-empty)
    let b_debounce = bridge.clone();
    let on_connection_edited: Arc<dyn Fn() + 'static> = Arc::new(move || {
        let token = local
            .create_auto_fetch_token
            .get_untracked()
            .wrapping_add(1);
        local.create_auto_fetch_token.set(token);
        let b_task = b_debounce.clone();
        spawn(async move {
            timer(Duration::from_millis(550)).await;
            if local.create_auto_fetch_token.get_untracked() != token {
                return;
            }
            if !local.create_step_two.get_untracked() {
                return;
            }
            let base = form.base_url.get_untracked().trim().to_string();
            let key = local.create_api_key.get_untracked().trim().to_string();
            let no_key = form.no_key.get_untracked();
            if base.is_empty() || (!no_key && key.is_empty()) {
                return;
            }
            let models_url = {
                let u = form.models_url.get_untracked().trim().to_string();
                (!u.is_empty()).then_some(u)
            };
            let proxy_url = {
                let u = form.proxy_url.get_untracked().trim().to_string();
                (!u.is_empty()).then_some(u)
            };
            b_task.send(ManagementCommand::FetchDraftProviderModels {
                wire_api: form.wire_api.get_untracked(),
                base_url: base,
                models_url,
                api_key: (!key.is_empty()).then_some(key),
                proxy_url,
                direct_connect: form.direct_connect.get_untracked(),
                headers_json: form.headers_json.get_untracked(),
            });
        });
    });

    // Preset banner + Change preset
    let banner_title = form.preset_display_name.get().unwrap_or_else(|| {
        locale
            .tr("Custom Provider", "自定义供应商", "自訂供應商")
            .to_string()
    });
    let banner_brand = active_preset
        .as_ref()
        .map(|pr| pr.brand_identity.clone())
        .unwrap_or_else(|| form.icon.get());

    let banner = tonal_card(theme)
        .p(px(14.0))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .min_w(px(0.0))
                .flex_1()
                .child(ws_bare_provider_mark(&banner_brand, 24.0, theme))
                .child(
                    view()
                        .flex_col()
                        .gap(px(2.0))
                        .min_w(px(0.0))
                        .flex_1()
                        .child(
                            text(banner_title)
                                .text_size(px(14.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.fg)
                                .truncate(),
                        )
                        .child(
                            text(
                                active_preset
                                    .as_ref()
                                    .and_then(|pr| pr.plan_note.clone())
                                    .unwrap_or_else(|| {
                                        locale
                                            .tr(
                                                "Review connection details and models before saving.",
                                                "保存前请核对连接信息与默认模型。",
                                                "儲存前請核對連線資訊與預設模型。",
                                            )
                                            .to_string()
                                    }),
                            )
                            .text_size(px(11.5))
                            .text_color(theme.fg_muted)
                            .truncate(),
                        ),
                ),
        )
        .child(secondary_btn(
            locale.tr("Change preset", "更换预设", "更換預設"),
            None,
            false,
            true,
            28.0,
            theme,
            move || local.create_step_two.set(false),
        ));

    // Conditional Region selector
    let region_section = active_preset
        .as_ref()
        .filter(|pr| !pr.regions.is_empty())
        .map(|pr| {
            let cur_reg = form.region_id.get();
            let pr_default = pr.clone();
            let mut row = view().flex_row().items_center().flex_wrap().gap(px(6.0));
            let def_active = cur_reg.is_none();
            row = row.child(region_chip(
                locale.tr("Default", "默认区域", "預設區域").to_string(),
                def_active,
                theme,
                move || {
                    form.region_id.set(None);
                    form.base_url.set(pr_default.base_url.clone());
                    form.protocol_urls.set(pr_default.endpoints.clone());
                    form.models_url
                        .set(pr_default.models_url.clone().unwrap_or_default());
                    form.signup_url.set(pr_default.signup_url.clone());
                },
            ));
            for reg in &pr.regions {
                let active = cur_reg.as_deref() == Some(reg.id.as_str());
                let reg_c = reg.clone();
                row = row.child(region_chip(reg.label.clone(), active, theme, move || {
                    form.region_id.set(Some(reg_c.id.clone()));
                    form.base_url.set(reg_c.base_url.clone());
                    form.protocol_urls.set(reg_c.endpoints.clone());
                    if let Some(mu) = &reg_c.models_url {
                        form.models_url.set(mu.clone());
                    }
                    if let Some(su) = &reg_c.signup_url {
                        form.signup_url.set(Some(su.clone()));
                    }
                }));
            }
            tonal_card(theme)
                .p(px(12.0))
                .gap(px(8.0))
                .child(
                    text(locale.tr("Region", "服务区域", "服務區域"))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg),
                )
                .child(row)
                .into_element()
        });

    let form_sections = render_provider_form_sections(
        true,
        form,
        local,
        p.create_fetching_models,
        locale,
        theme,
        bridge.clone(),
        Some(on_connection_edited),
    );

    let err_banner = local
        .create_form_error
        .get()
        .or(p.error.clone())
        .map(|msg| callout_banner(icons::alert_triangle(), msg, theme.danger, None, theme));

    let b_cancel = bridge.clone();
    let b_submit = bridge;
    let footer = view()
        .w_full()
        .flex_shrink_0()
        .bg(theme.card_surface)
        .border_t_1()
        .border_color(theme.divider_border)
        .child(centered_stage(
            PROVIDERS_STAGE_MAX_WIDTH,
            24.0,
            view()
                .w_full()
                .py(px(12.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(ghost_btn(
                    locale.tr("All presets", "全部预设", "全部預設"),
                    Some(icons::chevron_left()),
                    false,
                    false,
                    30.0,
                    theme,
                    move || local.create_step_two.set(false),
                ))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(secondary_btn(
                            locale.tr("Cancel", "取消", "取消"),
                            None,
                            false,
                            true,
                            30.0,
                            theme,
                            move || b_cancel.send(ManagementCommand::CancelCreateProviderPage),
                        ))
                        .child(accent_cta_btn(
                            locale.tr("Create Provider", "创建供应商", "建立供應商"),
                            None,
                            p.busy,
                            30.0,
                            theme,
                            move || match build_provider_form_submit(None, form, local, locale) {
                                Ok(submit) => {
                                    local.create_form_error.set(None);
                                    b_submit.send(ManagementCommand::SaveProviderForm(Box::new(
                                        submit,
                                    )));
                                }
                                Err(err) => local.create_form_error.set(Some(err)),
                            },
                        )),
                ),
        ));

    let mut content = view()
        .w_full()
        .py(px(18.0))
        .flex_col()
        .gap(px(14.0))
        .child(banner)
        .children(region_section)
        .children(err_banner);
    for sec in form_sections {
        content = content.child(sec);
    }

    view()
        .size_full()
        .flex_col()
        .min_h(px(0.0))
        .min_w(px(0.0))
        .bg(theme.canvas_bg)
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .child(centered_stage(PROVIDERS_STAGE_MAX_WIDTH, 24.0, content)),
        )
        .child(footer)
        .into_element()
}

fn region_chip(
    label: String,
    active: bool,
    theme: NshTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let bg = if active {
        with_alpha(theme.primary, if theme.dark { 0.22 } else { 0.14 })
    } else {
        theme.nested_tile_bg()
    };
    let fg = if active {
        theme.primary
    } else {
        theme.fg_secondary
    };
    button()
        .on_press(on_press)
        .h(px(28.0))
        .px(px(10.0))
        .rounded(px(7.0))
        .bg(bg)
        .flex_row()
        .items_center()
        .child(
            text(label)
                .text_size(px(11.5))
                .font_weight(if active {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(fg),
        )
        .into_element()
}
