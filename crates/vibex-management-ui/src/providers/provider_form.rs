//! Unified borderless Provider Form shared between Create Step 2 and the
//! Shared Provider Settings (`Advanced`) tab.

use std::sync::Arc;

use nsh_base::button;
use nsh_core::prelude::*;
use vibex_core::ProviderModelWireApi;
use vibex_nsh_ui::{
    NshLocale, NshTheme, ghost_btn, icons, multiline_field, muted_pill, secondary_btn,
    secret_field, section_card, text_field, toggle_switch, with_alpha,
};

use crate::{
    bridge::{
        ManagementBridge, ManagementCommand, ProviderFormSubmit, validate_proxy_url,
        wire_api_short_label,
    },
    providers::{ProviderFormSignals, ProvidersLocalState},
};

/// Render the unified Basics / Connection / Request / Advanced sections.
#[allow(clippy::too_many_arguments)]
pub fn render_provider_form_sections(
    is_create: bool,
    form: ProviderFormSignals,
    local: ProvidersLocalState,
    fetching_models: bool,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
    on_connection_edited: Option<Arc<dyn Fn() + 'static>>,
) -> Vec<AnyElement> {
    let mut sections = Vec::new();

    // ── 1. Basics ────────────────────────────────────────────────────────
    let cur_wire = form.wire_api.get();
    let mut kind_chips = view().flex_row().items_center().flex_wrap().gap(px(6.0));
    for wire in ProviderModelWireApi::ALL {
        let active = wire == cur_wire;
        let bg = if active {
            with_alpha(theme.primary, if theme.dark { 0.22 } else { 0.14 })
        } else {
            theme.segmented_track(true)
        };
        let fg = if active {
            theme.primary
        } else {
            theme.fg_secondary
        };
        kind_chips = kind_chips.child(
            button()
                .on_press(move || form.wire_api.set(wire))
                .h(px(26.0))
                .px(px(9.0))
                .rounded(px(7.0))
                .bg(bg)
                .flex_row()
                .items_center()
                .child(
                    text(wire_api_short_label(wire))
                        .text_size(px(11.5))
                        .font_weight(if active {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(fg),
                ),
        );
    }

    let cur_category = form.category.get();
    let mut category_chips = view().flex_row().items_center().flex_wrap().gap(px(6.0));
    for (cat_key, label) in [
        ("vendor", locale.tr("Vendor", "官方厂商", "官方廠商")),
        ("relay", locale.tr("Relay", "中转服务", "中轉服務")),
        ("local", locale.tr("Local", "本地运行", "本機執行")),
    ] {
        let active = cur_category.eq_ignore_ascii_case(cat_key)
            || (cur_category.trim().is_empty() && cat_key == "vendor");
        let bg = if active {
            with_alpha(theme.primary, if theme.dark { 0.22 } else { 0.14 })
        } else {
            theme.segmented_track(true)
        };
        let fg = if active {
            theme.primary
        } else {
            theme.fg_secondary
        };
        category_chips = category_chips.child(
            button()
                .on_press(move || form.category.set(cat_key.to_string()))
                .h(px(26.0))
                .px(px(9.0))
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
                ),
        );
    }

    let basics_body = view()
        .w_full()
        .p(px(10.0))
        .flex_col()
        .gap(px(12.0))
        .child(field_pair(
            labeled_field(
                locale.tr("Display name", "显示名称", "顯示名稱"),
                None,
                text_field(
                    move || form.display_name.get(),
                    locale.tr("e.g. DeepSeek", "例如 DeepSeek", "例如 DeepSeek"),
                    false,
                    false,
                    true,
                    None,
                    theme,
                    move |v| form.display_name.set(v),
                ),
                theme,
            ),
            labeled_field(
                locale.tr("Note", "备注", "備註"),
                None,
                text_field(
                    move || form.note.get(),
                    locale.tr("Optional note", "可选备注", "可選備註"),
                    false,
                    false,
                    true,
                    None,
                    theme,
                    move |v| form.note.set(v),
                ),
                theme,
            ),
        ))
        .child(labeled_field(
            locale.tr("Kind", "供应商类别", "供應商類別"),
            None,
            category_chips.into_element(),
            theme,
        ))
        .child(labeled_field(
            locale.tr("Website", "官网地址", "官網網址"),
            None,
            text_field(
                move || form.website.get(),
                "https://...",
                true,
                false,
                true,
                None,
                theme,
                move |v| form.website.set(v),
            ),
            theme,
        ))
        .child(labeled_field(
            locale.tr("Protocol family", "协议类型", "協定類型"),
            None,
            kind_chips.into_element(),
            theme,
        ))
        .into_element();

    sections.push(
        section_card(
            Some(locale.tr("Basics", "基本信息", "基本資訊")),
            None,
            None,
            vec![basics_body],
            theme,
        )
        .into_element(),
    );

    // ── 2. Connection ────────────────────────────────────────────────────
    let mut conn_col = view().w_full().p(px(10.0)).flex_col().gap(px(12.0));

    if is_create {
        let signup_action = form
            .signup_url
            .get()
            .filter(|s| !s.trim().is_empty())
            .map(|url| {
                let b_url = bridge.clone();
                ghost_btn(
                    locale.tr("Get a Key", "获取密钥", "取得金鑰"),
                    Some(icons::external_link()),
                    false,
                    false,
                    24.0,
                    theme,
                    move || b_url.send(ManagementCommand::OpenExternalUrl { url: url.clone() }),
                )
            });

        let on_conn_key = on_connection_edited.clone();
        let key_hint = if form.no_key.get() {
            Some(locale.tr(
                "Optional for this local or keyless Provider.",
                "该本地或免密钥供应商可留空。",
                "該本機或免金鑰供應商可留空。",
            ))
        } else {
            None
        };

        let key_header = view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .child(
                text(locale.tr("API Key", "API 密钥", "API 金鑰"))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg),
            )
            .children(signup_action);

        let mut key_block = view()
            .w_full()
            .flex_col()
            .gap(px(5.0))
            .child(key_header)
            .child(secret_field(
                move || local.create_api_key.get(),
                locale.tr("sk-...", "sk-...", "sk-..."),
                local.create_api_key_revealed,
                true,
                None,
                theme,
                move |v| {
                    local.create_api_key.set(v);
                    if let Some(cb) = &on_conn_key {
                        cb();
                    }
                },
                None,
            ));
        if let Some(h) = key_hint {
            key_block = key_block.child(text(h).text_size(px(11.0)).text_color(theme.fg_muted));
        }
        conn_col = conn_col.child(key_block);
    }

    let on_conn_url = on_connection_edited;
    conn_col = conn_col.child(labeled_field(
        locale.tr("API address", "API 地址", "API 位址"),
        None,
        text_field(
            move || form.base_url.get(),
            "https://api.example.com/v1",
            true,
            false,
            true,
            None,
            theme,
            move |v| {
                form.base_url.set(v);
                if let Some(cb) = &on_conn_url {
                    cb();
                }
            },
        ),
        theme,
    ));

    // Collapsible 7 per-protocol URLs
    let proto_open = form.protocol_urls_open.get();
    let proto_count = form
        .protocol_urls
        .get()
        .iter()
        .filter(|(_, v)| !v.trim().is_empty())
        .count();

    let mut proto_toggle_row = button()
        .on_press(move || {
            form.protocol_urls_open
                .set(!form.protocol_urls_open.get_untracked());
        })
        .h(px(28.0))
        .px(px(8.0))
        .rounded(px(7.0))
        .bg(theme.nested_tile_bg())
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(
            svg(if proto_open {
                icons::chevron_down()
            } else {
                icons::chevron_right()
            })
            .size(px(12.0))
            .text_color(theme.fg_muted),
        )
        .child(
            text(locale.tr(
                "Per-protocol API addresses",
                "分协议 API 地址",
                "分協定 API 位址",
            ))
            .text_size(px(11.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.fg_secondary),
        );
    if proto_count > 0 {
        proto_toggle_row =
            proto_toggle_row.child(muted_pill(proto_count.to_string(), false, theme));
    }
    conn_col = conn_col.child(view().flex_row().child(proto_toggle_row));

    if proto_open {
        let mut proto_grid = view()
            .w_full()
            .p(px(10.0))
            .rounded(px(9.0))
            .bg(theme.nested_tile_bg())
            .flex_col()
            .gap(px(8.0));
        for wire in ProviderModelWireApi::ALL {
            proto_grid = proto_grid.child(labeled_field(
                wire_api_short_label(wire),
                None,
                text_field(
                    move || {
                        form.protocol_urls
                            .get()
                            .iter()
                            .find(|(k, _)| *k == wire)
                            .map(|(_, v)| v.clone())
                            .unwrap_or_default()
                    },
                    locale.tr(
                        "Inherit primary API address",
                        "留空则继承主 API 地址",
                        "留空則繼承主 API 位址",
                    ),
                    true,
                    false,
                    true,
                    None,
                    theme,
                    move |v| {
                        let mut list = form.protocol_urls.get_untracked();
                        list.retain(|(k, _)| *k != wire);
                        if !v.trim().is_empty() {
                            list.push((wire, v));
                        }
                        form.protocol_urls.set(list);
                    },
                ),
                theme,
            ));
        }
        conn_col = conn_col.child(proto_grid);
    }

    sections.push(
        section_card(
            Some(locale.tr("Connection", "连接配置", "連線設定")),
            None,
            None,
            vec![conn_col.into_element()],
            theme,
        )
        .into_element(),
    );

    // ── 3. Request (Models on Create + URLs + Proxy) ─────────────────────
    let mut req_col = view().w_full().p(px(10.0)).flex_col().gap(px(12.0));

    if is_create {
        let models = local.create_models.get();
        let default_model = local.create_default_model.get();
        let b_fetch = bridge;

        let fetch_btn = dynamic(move || {
            let b_fetch = b_fetch.clone();
            secondary_btn(
                if fetching_models {
                    locale.tr("Fetching", "获取中", "取得中")
                } else {
                    locale.tr("Fetch models", "拉取模型", "拉取模型")
                },
                Some(icons::refresh()),
                fetching_models || form.base_url.get().trim().is_empty(),
                true,
                26.0,
                theme,
                move || {
                    b_fetch.send(ManagementCommand::FetchDraftProviderModels {
                        wire_api: form.wire_api.get_untracked(),
                        base_url: form.base_url.get_untracked(),
                        models_url: non_empty(form.models_url.get_untracked()),
                        api_key: non_empty(local.create_api_key.get_untracked()),
                        proxy_url: non_empty(form.proxy_url.get_untracked()),
                        direct_connect: form.direct_connect.get_untracked(),
                        headers_json: form.headers_json.get_untracked(),
                    });
                },
            )
            .into_element()
        })
        .into_element();

        let mut chip_wrap = view().w_full().flex_row().flex_wrap().gap(px(6.0));
        for m in &models {
            let is_def = m == &default_model;
            let m_set = m.clone();
            let m_rm = m.clone();
            let chip_bg = if is_def {
                with_alpha(theme.primary, if theme.dark { 0.22 } else { 0.14 })
            } else {
                theme.nested_tile_bg()
            };
            chip_wrap = chip_wrap.child(
                view()
                    .h(px(26.0))
                    .pl(px(8.0))
                    .pr(px(4.0))
                    .rounded(px(7.0))
                    .bg(chip_bg)
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        button()
                            .on_press(move || local.create_default_model.set(m_set.clone()))
                            .flex_row()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                svg(if is_def {
                                    icons::star_filled()
                                } else {
                                    icons::star()
                                })
                                .size(px(11.0))
                                .text_color(if is_def {
                                    theme.warning
                                } else {
                                    theme.fg_muted
                                }),
                            )
                            .child(
                                text(m.clone())
                                    .text_size(px(11.5))
                                    .font_family(SharedString::from("monospace"))
                                    .text_color(if is_def { theme.primary } else { theme.fg }),
                            ),
                    )
                    .child(
                        button()
                            .on_press(move || {
                                let mut next = local.create_models.get_untracked();
                                next.retain(|id| id != &m_rm);
                                local.create_models.set(next.clone());
                                if local.create_default_model.get_untracked() == m_rm {
                                    local
                                        .create_default_model
                                        .set(next.first().cloned().unwrap_or_default());
                                }
                            })
                            .size(px(18.0))
                            .rounded(px(4.0))
                            .flex_row()
                            .items_center()
                            .justify_center()
                            .child(
                                svg(icons::x_mark())
                                    .size(px(10.0))
                                    .text_color(theme.fg_muted),
                            ),
                    ),
            );
        }

        let add_model_row = view()
            .w_full()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(view().flex_1().min_w(px(0.0)).child(text_field(
                move || local.create_custom_model_input.get(),
                locale.tr(
                    "Add model ID (e.g. deepseek-chat)",
                    "输入模型 ID（如 deepseek-chat）",
                    "輸入模型 ID（如 deepseek-chat）",
                ),
                true,
                false,
                true,
                None,
                theme,
                move |v| local.create_custom_model_input.set(v),
            )))
            .child(secondary_btn(
                locale.tr("Add", "添加", "新增"),
                Some(icons::plus()),
                false,
                true,
                32.0,
                theme,
                move || {
                    let raw = local.create_custom_model_input.get_untracked();
                    let trimmed = raw.trim();
                    if trimmed.is_empty() {
                        return;
                    }
                    let mut next = local.create_models.get_untracked();
                    if !next.iter().any(|m| m == trimmed) {
                        next.push(trimmed.to_string());
                        local.create_models.set(next);
                    }
                    if local.create_default_model.get_untracked().is_empty() {
                        local.create_default_model.set(trimmed.to_string());
                    }
                    local.create_custom_model_input.set(String::new());
                },
            ));

        req_col = req_col.child(
            view()
                .w_full()
                .flex_col()
                .gap(px(8.0))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            text(locale.tr("Models to turn on", "要启用的模型", "要啟用的模型"))
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg),
                        )
                        .child(fetch_btn),
                )
                .child(chip_wrap)
                .child(add_model_row),
        );
    }

    req_col = req_col
        .child(field_pair(
            labeled_field(
                locale.tr("Model list address", "模型列表地址", "模型清單位址"),
                None,
                text_field(
                    move || form.models_url.get(),
                    locale.tr(
                        "Optional /models override",
                        "可选 /models 地址",
                        "可選 /models 位址",
                    ),
                    true,
                    false,
                    true,
                    None,
                    theme,
                    move |v| form.models_url.set(v),
                ),
                theme,
            ),
            labeled_field(
                locale.tr("Sign-in address", "控制台 / 登录地址", "控制台 / 登入位址"),
                None,
                text_field(
                    move || form.login_url.get(),
                    "https://...",
                    true,
                    false,
                    true,
                    None,
                    theme,
                    move |v| form.login_url.set(v),
                ),
                theme,
            ),
        ))
        .child(field_pair(
            {
                let direct = form.direct_connect.get();
                let proxy_err_slot = dynamic(move || {
                    let proxy_val = form.proxy_url.get();
                    if let Some(err) = validate_proxy_url(&proxy_val).err() {
                        text(err)
                            .text_size(px(11.0))
                            .text_color(theme.danger)
                            .into_element()
                    } else {
                        view().size(px(0.0)).into_element()
                    }
                });
                let proxy_col = view()
                    .w_full()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        view()
                            .w_full()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(view().flex_1().min_w(px(0.0)).child(text_field(
                                move || form.proxy_url.get(),
                                "http://127.0.0.1:7890",
                                true,
                                false,
                                true,
                                None,
                                theme,
                                move |v| form.proxy_url.set(v),
                            )))
                            .child(
                                view()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .flex_shrink_0()
                                    .child(
                                        text(locale.tr("Direct", "直连", "直連"))
                                            .text_size(px(11.5))
                                            .text_color(theme.fg_secondary),
                                    )
                                    .child(toggle_switch(direct, false, theme, move || {
                                        form.direct_connect
                                            .set(!form.direct_connect.get_untracked());
                                    })),
                            ),
                    )
                    .child(proxy_err_slot);
                labeled_field(
                    locale.tr("Proxy URL", "代理地址", "代理位址"),
                    None,
                    proxy_col.into_element(),
                    theme,
                )
            },
            labeled_field(
                locale.tr("Proxy service", "中转服务标识", "中轉服務識別"),
                None,
                text_field(
                    move || form.proxy_service.get(),
                    locale.tr("Optional", "可选", "可選"),
                    false,
                    false,
                    true,
                    None,
                    theme,
                    move |v| form.proxy_service.set(v),
                ),
                theme,
            ),
        ));

    sections.push(
        section_card(
            Some(locale.tr("Request", "请求与网络", "請求與網路")),
            None,
            None,
            vec![req_col.into_element()],
            theme,
        )
        .into_element(),
    );

    // ── 4. Collapsible Advanced ──────────────────────────────────────────
    let adv_open = form.advanced_open.get();
    let adv_toggle = button()
        .on_press(move || form.advanced_open.set(!form.advanced_open.get_untracked()))
        .h(px(26.0))
        .px(px(8.0))
        .rounded(px(7.0))
        .bg(theme.nested_tile_bg())
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .child(
            svg(if adv_open {
                icons::chevron_down()
            } else {
                icons::chevron_right()
            })
            .size(px(12.0))
            .text_color(theme.fg_muted),
        )
        .child(
            text(if adv_open {
                locale.tr("Hide", "收起", "收合")
            } else {
                locale.tr("Show", "展开", "展開")
            })
            .text_size(px(11.5))
            .text_color(theme.fg_secondary),
        )
        .into_element();

    let mut adv_rows = Vec::new();
    if adv_open {
        let rg_only = form.route_groups_only.get();
        let adv_body = view()
            .w_full()
            .p(px(10.0))
            .flex_col()
            .gap(px(12.0))
            .child(labeled_field(
                locale.tr("Headers JSON", "自定义请求头 JSON", "自訂標頭 JSON"),
                Some(locale.tr(
                    "JSON object of extra HTTP headers. Existing secret headers are preserved.",
                    "JSON 对象格式的额外 HTTP 请求头；已有密钥头会被安全保留。",
                    "JSON 物件格式的額外 HTTP 標頭；既有密鑰標頭會被安全保留。",
                )),
                multiline_field(
                    move || form.headers_json.get(),
                    "{\n  \"X-Title\": \"Vibex\"\n}",
                    true,
                    72.0,
                    true,
                    theme,
                    move |v| form.headers_json.set(v),
                ),
                theme,
            ))
            .child(field_pair(
                labeled_field(
                    "models.dev id",
                    None,
                    text_field(
                        move || form.catalog_id.get(),
                        "openai",
                        true,
                        false,
                        true,
                        None,
                        theme,
                        move |v| form.catalog_id.set(v),
                    ),
                    theme,
                ),
                labeled_field(
                    locale.tr("Icon", "图标标识", "圖示識別"),
                    None,
                    text_field(
                        move || form.icon.get(),
                        "deepseek",
                        true,
                        false,
                        true,
                        None,
                        theme,
                        move |v| form.icon.set(v),
                    ),
                    theme,
                ),
            ))
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        view()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                text(locale.tr(
                                    "Route groups only",
                                    "仅用于路由组",
                                    "僅用於路由組",
                                ))
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg),
                            )
                            .child(
                                text(locale.tr(
                                    "Hide from individual Agent pickers and expose only via Route groups.",
                                    "不在单个 Agent 模型选择器中直接显示，仅通过路由组暴露。",
                                    "不在單個 Agent 模型選擇器中直接顯示，僅透過路由組暴露。",
                                ))
                                .text_size(px(11.0))
                                .text_color(theme.fg_muted),
                            ),
                    )
                    .child(toggle_switch(rg_only, false, theme, move || {
                        form.route_groups_only
                            .set(!form.route_groups_only.get_untracked());
                    })),
            )
            .into_element();
        adv_rows.push(adv_body);
    }

    sections.push(
        section_card(
            Some(locale.tr("Advanced", "高级选项", "進階選項")),
            Some(locale.tr(
                "Custom headers, catalog identity, and routing visibility.",
                "自定义请求头、目录标识与路由可见性。",
                "自訂標頭、目錄識別與路由可見性。",
            )),
            Some(adv_toggle),
            adv_rows,
            theme,
        )
        .into_element(),
    );

    sections
}

/// Validate and build a [`ProviderFormSubmit`] payload from local form signals.
pub fn build_provider_form_submit(
    profile_id: Option<String>,
    form: ProviderFormSignals,
    local: ProvidersLocalState,
    locale: NshLocale,
) -> Result<ProviderFormSubmit, String> {
    let display_name = form.display_name.get_untracked().trim().to_string();
    if display_name.is_empty() {
        return Err(locale
            .tr(
                "Display name is required.",
                "请填写显示名称。",
                "請填寫顯示名稱。",
            )
            .to_string());
    }
    let base_url = form.base_url.get_untracked().trim().to_string();
    let protocol_urls = form.protocol_urls.get_untracked();
    if base_url.is_empty() && protocol_urls.iter().all(|(_, u)| u.trim().is_empty()) {
        return Err(locale
            .tr(
                "Enter an API address or at least one protocol address.",
                "请填写 API 地址或至少一个分协议地址。",
                "請填寫 API 位址或至少一個分協定位址。",
            )
            .to_string());
    }
    let proxy_url = form.proxy_url.get_untracked().trim().to_string();
    if let Err(err) = validate_proxy_url(&proxy_url) {
        return Err(err.to_string());
    }
    let is_create = profile_id.is_none();
    Ok(ProviderFormSubmit {
        profile_id,
        preset_id: form.preset_id.get_untracked(),
        region_id: form.region_id.get_untracked(),
        display_name,
        category: form.category.get_untracked().trim().to_string(),
        note: form.note.get_untracked().trim().to_string(),
        website: form.website.get_untracked().trim().to_string(),
        wire_api: form.wire_api.get_untracked(),
        api_key: if is_create {
            local.create_api_key.get_untracked().trim().to_string()
        } else {
            String::new()
        },
        base_url,
        protocol_urls,
        models_url: form.models_url.get_untracked().trim().to_string(),
        login_url: form.login_url.get_untracked().trim().to_string(),
        proxy_url,
        direct_connect: form.direct_connect.get_untracked(),
        proxy_service: form.proxy_service.get_untracked().trim().to_string(),
        headers_json: form.headers_json.get_untracked(),
        catalog_id: form.catalog_id.get_untracked().trim().to_string(),
        icon: form.icon.get_untracked().trim().to_string(),
        route_groups_only: form.route_groups_only.get_untracked(),
        create_models: if is_create {
            local.create_models.get_untracked()
        } else {
            Vec::new()
        },
        create_default_model: if is_create {
            local
                .create_default_model
                .get_untracked()
                .trim()
                .to_string()
        } else {
            String::new()
        },
    })
}

fn non_empty(s: String) -> Option<String> {
    let t = s.trim().to_string();
    (!t.is_empty()).then_some(t)
}

pub fn labeled_field(
    label: impl Into<String>,
    hint: Option<&'static str>,
    control: AnyElement,
    theme: NshTheme,
) -> AnyElement {
    let mut col = view()
        .w_full()
        .flex_col()
        .gap(px(5.0))
        .child(
            text(label.into())
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg),
        )
        .child(control);
    if let Some(h) = hint {
        col = col.child(text(h).text_size(px(11.0)).text_color(theme.fg_muted));
    }
    col.into_element()
}

pub fn field_pair(left: AnyElement, right: AnyElement) -> AnyElement {
    view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .items_start()
        .gap(px(12.0))
        .child(view().flex_1().min_w(px(210.0)).child(left))
        .child(view().flex_1().min_w(px(210.0)).child(right))
        .into_element()
}
