//! Two-step Add Provider flow:
//! - Step 1: Categorized compact horizontal preset gallery (Custom top tile +
//!   Vendors / Relays / Local / Templates sections, responsive equal-width grid,
//!   single-row category pills & live search).
//! - Step 2: Connection & Models form inside the 1120px centered workbench
//!   stage (Preset banner, Region selector, unified `ProviderForm`, 550ms
//!   debounced auto-fetch models, sticky footer).

use std::sync::Arc;
use std::time::Duration;

use nsh_base::button;
use nsh_core::prelude::*;
use vibex_nsh_ui::{
    FilterChipItem, NshLocale, NshTheme, accent_cta_btn, callout_banner, centered_stage, ghost_btn,
    icon_btn, icons, muted_pill, pill_filter_bar, search_bar, secondary_btn, tonal_card,
    tonal_tooltip, with_alpha,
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
        ws_bare_provider_mark, ws_bare_provider_mark_named,
    },
    shared::{PROVIDERS_STAGE_MAX_WIDTH, STAGE_HORIZONTAL_PADDING},
};

/// Wider stage cap for the dense horizontal preset gallery so 4–6 compact
/// provider tiles breathe comfortably across desktop viewports.
pub const PRESET_GALLERY_STAGE_MAX_WIDTH: f32 = 1360.0;

const PRESET_GRID_GAP: f32 = 10.0;

/// Compute responsive column count (1..=6) for compact horizontal preset tiles
/// so tile widths stay readable (~220–265px) without clipping provider names.
pub fn preset_gallery_columns(inner_width: f32) -> usize {
    if !inner_width.is_finite() || inner_width < 460.0 {
        return 1;
    }
    let cols = ((inner_width + PRESET_GRID_GAP) / (220.0 + PRESET_GRID_GAP)).floor() as usize;
    cols.clamp(2, 6)
}

/// Extract a clean compact host/domain label (e.g. `openai.com`,
/// `platform.moonshot.cn`) from a preset's website or endpoint URL.
pub fn compact_preset_host(preset: &ProviderPresetView) -> String {
    let raw = preset
        .website
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            let url = preset.base_url.trim();
            (!url.is_empty()).then_some(url)
        })
        .or_else(|| {
            preset
                .endpoints
                .iter()
                .map(|(_, url)| url.as_str())
                .find(|s| !s.trim().is_empty())
        })
        .unwrap_or_default();

    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let without_scheme = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .unwrap_or(trimmed);
    without_scheme
        .split(['/', '?', '#'])
        .next()
        .filter(|h| !h.is_empty())
        .unwrap_or(without_scheme)
        .to_string()
}

pub fn render_create_provider(
    snap: Arc<ManagementSnapshot>,
    local: ProvidersLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    render_create_provider_with_width(snap, local, confirm_modal, 1280.0, theme, bridge)
}

pub fn render_create_provider_with_width(
    snap: Arc<ManagementSnapshot>,
    local: ProvidersLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    workbench_width: f32,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    if local.create_step_two.get() {
        render_step_two(snap, local, theme, bridge)
    } else {
        render_step_one(snap, local, confirm_modal, workbench_width, theme)
    }
}

fn category_label(cat: PresetCategoryKind, locale: NshLocale) -> &'static str {
    match cat {
        PresetCategoryKind::Vendor => locale.tr("Providers", "供应商", "供應商"),
        PresetCategoryKind::Relay => locale.tr("Relays", "中转", "中轉"),
        PresetCategoryKind::Local => locale.tr("Local", "本机", "本機"),
        PresetCategoryKind::UserDefined => locale.tr("Templates", "模板", "範本"),
    }
}

fn category_icon(cat: PresetCategoryKind) -> nsh_core::element::ImageSrc {
    match cat {
        PresetCategoryKind::Vendor => icons::network(),
        PresetCategoryKind::Relay => icons::route(),
        PresetCategoryKind::Local => icons::server(),
        PresetCategoryKind::UserDefined => icons::sparkles(),
    }
}

fn category_id(cat: PresetCategoryKind) -> &'static str {
    match cat {
        PresetCategoryKind::Vendor => "vendor",
        PresetCategoryKind::Relay => "relay",
        PresetCategoryKind::Local => "local",
        PresetCategoryKind::UserDefined => "template",
    }
}

fn category_from_id(id: &str) -> Option<PresetCategoryKind> {
    match id {
        "vendor" => Some(PresetCategoryKind::Vendor),
        "relay" => Some(PresetCategoryKind::Relay),
        "local" => Some(PresetCategoryKind::Local),
        "template" => Some(PresetCategoryKind::UserDefined),
        _ => None,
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
    snap: Arc<ManagementSnapshot>,
    local: ProvidersLocalState,
    confirm_modal: Signal<Option<ConfirmModalState>>,
    workbench_width: f32,
    theme: NshTheme,
) -> AnyElement {
    let locale = snap.locale;
    let p = snap.providers_section.clone();
    let query = local.preset_search.get();
    let active_cat = local.preset_category_filter.get();

    let inner_width = (workbench_width.min(PRESET_GALLERY_STAGE_MAX_WIDTH)
        - STAGE_HORIZONTAL_PADDING * 2.0)
        .max(0.0);
    let columns = preset_gallery_columns(inner_width);

    let canonical_order = [
        PresetCategoryKind::Vendor,
        PresetCategoryKind::Relay,
        PresetCategoryKind::Local,
        PresetCategoryKind::UserDefined,
    ];

    // Count presets matching search per category so filter pills reflect live results.
    let search_matched: Vec<&ProviderPresetView> = p
        .presets
        .iter()
        .filter(|pr| preset_matches_search(pr, &query))
        .collect();

    let count_for = |cat: PresetCategoryKind| -> usize {
        search_matched
            .iter()
            .filter(|pr| pr.category == cat)
            .count()
    };

    let has_user_presets = p.presets.iter().any(|pr| pr.is_user_defined);
    let mut filter_chips = vec![FilterChipItem::new("all", locale.tr("All", "全部", "全部"))];
    for cat in [
        PresetCategoryKind::Vendor,
        PresetCategoryKind::Relay,
        PresetCategoryKind::Local,
    ] {
        filter_chips.push(
            FilterChipItem::new(category_id(cat), category_label(cat, locale))
                .with_count(count_for(cat)),
        );
    }
    if has_user_presets {
        filter_chips.push(
            FilterChipItem::new(
                category_id(PresetCategoryKind::UserDefined),
                category_label(PresetCategoryKind::UserDefined, locale),
            )
            .with_count(count_for(PresetCategoryKind::UserDefined)),
        );
    }

    let selected_filter_id = active_cat.map(category_id).unwrap_or("all");

    let toolbar = view()
        .w_full()
        .min_w(px(0.0))
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(view().flex_shrink_0().child(pill_filter_bar(
            filter_chips,
            selected_filter_id,
            theme,
            move |id| {
                local.preset_category_filter.set(category_from_id(&id));
            },
        )))
        .child(
            view()
                .w(px(280.0))
                .max_w(px(360.0))
                .flex_shrink_0()
                .child(search_bar(
                    local.preset_search,
                    locale.tr(
                        "Search presets, hosts, or models",
                        "搜索供应商、域名或模型",
                        "搜尋供應商、網域或模型",
                    ),
                    false,
                    32.0,
                    theme,
                    |_| {},
                )),
        );

    // Top standalone Custom tile sized identically to preset tiles below via
    // bare zero-padding flex cells so every column aligns to the pixel.
    let custom_tile = render_custom_tile(locale, theme, move || {
        local.create_form.load_seed(&ProviderFormSeed::default());
        local.create_api_key.set(String::new());
        local.create_models.set(Vec::new());
        local.create_default_model.set(String::new());
        local.create_form_error.set(None);
        local.create_step_two.set(true);
    });
    let mut custom_row = view()
        .w_full()
        .flex_row()
        .items_stretch()
        .gap(px(PRESET_GRID_GAP))
        .child(view().flex_1().min_w(px(0.0)).child(custom_tile));
    for _ in 1..columns {
        custom_row = custom_row.child(view().flex_1().min_w(px(0.0)));
    }

    // Categorized preset sections matching the compact multi-column layout.
    let mut sections_col = view().w_full().flex_col().gap(px(20.0));
    let mut any_rendered = false;

    for cat in canonical_order {
        if let Some(only) = active_cat
            && only != cat
        {
            continue;
        }
        let items: Vec<&ProviderPresetView> = search_matched
            .iter()
            .copied()
            .filter(|pr| pr.category == cat)
            .collect();
        if items.is_empty() {
            continue;
        }
        any_rendered = true;

        let heading = view()
            .w_full()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .child(
                svg(category_icon(cat))
                    .size(px(14.0))
                    .text_color(theme.fg_muted)
                    .flex_shrink_0(),
            )
            .child(
                text(category_label(cat, locale))
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg_secondary),
            )
            .child(
                text(items.len().to_string())
                    .text_size(px(11.5))
                    .tabular_nums()
                    .text_color(theme.fg_muted),
            );

        let mut grid = view().w_full().flex_col().gap(px(PRESET_GRID_GAP));
        for chunk in items.chunks(columns) {
            let mut row = view()
                .w_full()
                .flex_row()
                .items_stretch()
                .gap(px(PRESET_GRID_GAP));
            for preset in chunk {
                row = row.child(view().flex_1().min_w(px(0.0)).child(render_preset_tile(
                    preset,
                    local,
                    confirm_modal,
                    locale,
                    theme,
                )));
            }
            for _ in chunk.len()..columns {
                row = row.child(view().flex_1().min_w(px(0.0)));
            }
            grid = grid.child(row);
        }

        sections_col = sections_col.child(
            view()
                .w_full()
                .flex_col()
                .gap(px(10.0))
                .child(heading)
                .child(grid),
        );
    }

    if !any_rendered {
        sections_col = sections_col.child(
            tonal_card(theme).p(px(20.0)).child(
                text(locale.tr(
                    "No preset matches your search. Start from Custom above.",
                    "没有匹配的预设，可点击上方「自定义」手动配置。",
                    "沒有符合的預設，可點擊上方「自訂」手動設定。",
                ))
                .text_size(px(12.5))
                .text_color(theme.fg_muted),
            ),
        );
    }

    let stage = view()
        .w_full()
        .pt(px(18.0))
        .pb(px(40.0))
        .flex_col()
        .gap(px(18.0))
        .child(toolbar)
        .child(custom_row)
        .child(sections_col);

    scroll()
        .size_full()
        .min_h(px(0.0))
        .w_full()
        .bg(theme.canvas_bg)
        .child(centered_stage(
            PRESET_GALLERY_STAGE_MAX_WIDTH,
            STAGE_HORIZONTAL_PADDING,
            stage,
        ))
        .into_element()
}

fn render_custom_tile(
    locale: NshLocale,
    theme: NshTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let hover_bg = theme.card_hover_bg;
    let hover_border = theme.card_hover_border;
    let title = locale.tr("Custom", "自定义", "自訂");
    let subtitle = locale.tr(
        "Any OpenAI- or Anthropic-compatible address",
        "任意兼容 OpenAI 或 Anthropic 的地址",
        "任意相容 OpenAI 或 Anthropic 的位址",
    );

    view()
        .w_full()
        .h_full()
        .min_w(px(0.0))
        .min_h(px(58.0))
        .px(px(12.0))
        .py(px(10.0))
        .rounded(px(10.0))
        .bg(theme.card_surface)
        .border_1()
        .border_color(theme.card_border)
        .overflow_hidden()
        .flex_row()
        .items_center()
        .gap(px(11.0))
        .transition_colors()
        .duration(110.0)
        .ease_out()
        .hover(move |s| s.bg(hover_bg).border_color(hover_border))
        .cursor_pointer()
        .tooltip(tonal_tooltip(subtitle, theme))
        .on_press(on_press)
        .child(
            view()
                .size(px(30.0))
                .flex_shrink_0()
                .flex_row()
                .items_center()
                .justify_center()
                .child(
                    svg(icons::sliders())
                        .size(px(21.0))
                        .text_color(theme.fg_secondary),
                ),
        )
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .flex_col()
                .gap(px(2.0))
                .child(
                    text(title)
                        .w_full()
                        .min_w(px(0.0))
                        .text_size(px(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.fg)
                        .truncate(),
                )
                .child(
                    text(subtitle)
                        .w_full()
                        .min_w(px(0.0))
                        .text_size(px(11.5))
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
    let hover_bg = theme.card_hover_bg;
    let hover_border = theme.card_hover_border;
    let preset_click = preset.clone();

    // Only surface a single compact pill when it conveys a real distinction
    // (Template / No Key / Plan) so ordinary vendor tiles stay clean & scannable.
    let tag: Option<AnyElement> = if preset.is_user_defined {
        Some(muted_pill(locale.tr("Template", "模板", "範本"), false, theme).into_element())
    } else if preset.no_key {
        Some(muted_pill(locale.tr("No Key", "无需 Key", "無需 Key"), false, theme).into_element())
    } else if preset.plan_note.is_some() {
        Some(muted_pill(locale.tr("Plan", "套餐", "方案"), false, theme).into_element())
    } else {
        None
    };

    let host = compact_preset_host(preset);
    let subline = if !host.is_empty() {
        host
    } else {
        preset.plan_note.clone().unwrap_or_default()
    };

    let mut title_row = view()
        .w_full()
        .min_w(px(0.0))
        .overflow_hidden()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(
            text(preset.display_name.clone())
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .text_size(px(13.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg)
                .truncate(),
        );
    if let Some(pill) = tag {
        title_row = title_row.child(view().flex_shrink_0().child(pill));
    }

    let mut text_col = view()
        .flex_1()
        .min_w(px(0.0))
        .overflow_hidden()
        .flex_col()
        .gap(px(2.0))
        .child(title_row);

    if !subline.is_empty() {
        text_col = text_col.child(
            text(subline)
                .w_full()
                .min_w(px(0.0))
                .text_size(px(11.5))
                .text_color(theme.fg_muted)
                .truncate(),
        );
    }

    let delete_btn = preset.is_user_defined.then(|| {
        let pid = preset.id.clone();
        let pname = preset.display_name.clone();
        let remove_tip = locale.tr("Remove template", "移除该模板", "移除該範本");
        view()
            .flex_shrink_0()
            .on_press(|_: &PressEvent| {})
            .tooltip(tonal_tooltip(remove_tip, theme))
            .child(icon_btn(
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
            ))
    });

    let mut tile = view()
        .w_full()
        .h_full()
        .min_w(px(0.0))
        .min_h(px(58.0))
        .px(px(12.0))
        .py(px(10.0))
        .rounded(px(10.0))
        .bg(theme.card_surface)
        .border_1()
        .border_color(theme.card_border)
        .overflow_hidden()
        .flex_row()
        .items_center()
        .gap(px(11.0))
        .transition_colors()
        .duration(110.0)
        .ease_out()
        .hover(move |s| s.bg(hover_bg).border_color(hover_border))
        .cursor_pointer()
        .on_press(move || apply_preset_to_form(&preset_click, local))
        .child(
            view()
                .size(px(30.0))
                .flex_shrink_0()
                .flex_row()
                .items_center()
                .justify_center()
                .child(ws_bare_provider_mark_named(
                    &preset.brand_identity,
                    &preset.display_name,
                    26.0,
                    theme,
                )),
        )
        .child(text_col)
        .children(delete_btn);

    if let Some(plan) = preset.plan_note.as_deref().filter(|s| !s.trim().is_empty()) {
        tile = tile.tooltip(tonal_tooltip(
            format!("{} · {plan}", preset.display_name),
            theme,
        ));
    } else if preset.display_name.chars().count() >= 18 {
        tile = tile.tooltip(tonal_tooltip(preset.display_name.clone(), theme));
    }

    tile.into_element()
}

fn render_step_two(
    snap: Arc<ManagementSnapshot>,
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
