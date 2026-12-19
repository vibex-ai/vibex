//! Borderless inline Model Editor and Root-layer 2-pane Fetch-and-Choose
//! Models Modal for Shared Providers (zero price/cost/quota fields).

use std::collections::BTreeSet;
use std::sync::Arc;

use nsh_base::button;
use nsh_core::prelude::*;
use vibex_core::{ProviderModelWireApi, ProviderReasoningEffortLevel};
use vibex_nsh_ui::{
    NshLocale, NshTheme, SegmentItem, danger_btn, ghost_btn, icons, modal_dialog, muted_pill,
    primary_btn, search_bar, secondary_btn, segmented_control, status_badge, text_field,
    tonal_tile, with_alpha,
};

use crate::{
    bridge::{
        ManagementBridge, ManagementCommand, ProviderModelEditSubmit, ProviderModelView,
        format_compact_tokens, reasoning_effort_label, wire_api_short_label,
    },
    providers::{
        ProvidersLocalState,
        provider_form::{field_pair, labeled_field},
    },
};

const CONTEXT_PRESETS: &[(u64, &str)] = &[
    (128_000, "128k"),
    (200_000, "200k"),
    (256_000, "256k"),
    (512_000, "512k"),
    (1_000_000, "1M"),
];

const OUTPUT_PRESETS: &[(u64, &str)] = &[
    (4_096, "4k"),
    (8_192, "8k"),
    (16_384, "16k"),
    (32_768, "32k"),
    (65_536, "64k"),
    (128_000, "128k"),
];

/// Inline borderless Model Editor shown beneath an expanded model row.
pub fn render_inline_model_editor(
    profile_id: String,
    model: &ProviderModelView,
    busy: bool,
    local: ProvidersLocalState,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    let cur_wire = local.model_edit_wire_api.get();
    let reasoning_state = local.model_edit_reasoning.get();
    let reasoning_enabled = reasoning_state != Some(false);
    let cur_efforts = local.model_edit_efforts.get();

    // Wire API chips (Inherit + ProviderModelWireApi::ALL)
    let mut wire_chips = view().flex_row().items_center().flex_wrap().gap(px(6.0));
    wire_chips = wire_chips.child(chip_btn(
        locale.tr("Inherit", "继承默认", "繼承預設").to_string(),
        cur_wire.is_none(),
        theme,
        move || local.model_edit_wire_api.set(None),
    ));
    for wire in ProviderModelWireApi::ALL {
        let active = cur_wire == Some(wire);
        wire_chips = wire_chips.child(chip_btn(
            wire_api_short_label(wire).to_string(),
            active,
            theme,
            move || local.model_edit_wire_api.set(Some(wire)),
        ));
    }

    // Reasoning tri-state selector (Auto / Yes / No) + efforts
    let reasoning_idx = match reasoning_state {
        None => 0,
        Some(true) => 1,
        Some(false) => 2,
    };
    let mut reasoning_col = view().w_full().flex_col().gap(px(8.0)).child(
        view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .child(
                text(locale.tr("Reasoning", "支持思考 / 推理", "支援思考 / 推理"))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg),
            )
            .child(segmented_control(
                vec![
                    SegmentItem::text(locale.tr("Auto", "自动", "自動")),
                    SegmentItem::text(locale.tr("Yes", "支持", "支援")),
                    SegmentItem::text(locale.tr("No", "不支持", "不支援")),
                ],
                reasoning_idx,
                true,
                26.0,
                false,
                theme,
                move |picked| {
                    let next = match picked {
                        0 => None,
                        1 => Some(true),
                        _ => Some(false),
                    };
                    local.model_edit_reasoning.set(next);
                    if next == Some(false) {
                        // Turning off reasoning clears fixed reasoning efforts.
                        local.model_edit_efforts.set(Vec::new());
                        local.model_edit_efforts_text.set(String::new());
                    }
                },
            )),
    );

    if reasoning_enabled {
        let mut effort_chips = view().flex_row().items_center().flex_wrap().gap(px(6.0));
        for level in ProviderReasoningEffortLevel::ALL {
            let active = cur_efforts.contains(&level);
            effort_chips = effort_chips.child(chip_btn(
                reasoning_effort_label(level).to_string(),
                active,
                theme,
                move || {
                    let mut next = local.model_edit_efforts.get_untracked();
                    if let Some(pos) = next.iter().position(|e| *e == level) {
                        next.remove(pos);
                    } else {
                        next.push(level);
                    }
                    let txt = next
                        .iter()
                        .map(|e| reasoning_effort_label(*e))
                        .collect::<Vec<_>>()
                        .join(", ");
                    local.model_edit_efforts.set(next);
                    local.model_edit_efforts_text.set(txt);
                },
            ));
        }

        let catalog_suggest = (!model.catalog_suggested_efforts.is_empty()).then(|| {
            let suggested = model.catalog_suggested_efforts.clone();
            let labels = suggested
                .iter()
                .map(|e| reasoning_effort_label(*e))
                .collect::<Vec<_>>()
                .join(", ");
            ghost_btn(
                locale.tr_fmt(
                    "Adopt models.dev ({efforts})",
                    "采用 models.dev 建议 ({efforts})",
                    "採用 models.dev 建議 ({efforts})",
                    &[("efforts", labels)],
                ),
                Some(icons::sparkles()),
                false,
                false,
                24.0,
                theme,
                move || {
                    let txt = suggested
                        .iter()
                        .map(|e| reasoning_effort_label(*e))
                        .collect::<Vec<_>>()
                        .join(", ");
                    local.model_edit_efforts.set(suggested.clone());
                    local.model_edit_efforts_text.set(txt);
                },
            )
        });

        reasoning_col = reasoning_col
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .flex_wrap()
                    .gap(px(6.0))
                    .child(effort_chips)
                    .children(catalog_suggest),
            )
            .child(text_field(
                move || local.model_edit_efforts_text.get(),
                "low, medium, high (or high=high_thinking)",
                true,
                false,
                true,
                None,
                theme,
                move |v| {
                    let parsed = parse_efforts_csv(&v);
                    local.model_edit_efforts_text.set(v);
                    local.model_edit_efforts.set(parsed);
                },
            ));
    }

    // 3 Tri-state capabilities: Image, PDF, Temperature
    let caps_row = view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .gap(px(10.0))
        .child(tristate_cap(
            locale.tr("Image input", "图像输入", "影像輸入"),
            local.model_edit_image,
            locale,
            theme,
        ))
        .child(tristate_cap(
            locale.tr("PDF input", "PDF 输入", "PDF 輸入"),
            local.model_edit_pdf,
            locale,
            theme,
        ))
        .child(tristate_cap(
            locale.tr("Temperature", "温度参数", "溫度參數"),
            local.model_edit_temperature,
            locale,
            theme,
        ));

    // Context & Output token inputs with quick presets
    let ctx_col = view()
        .w_full()
        .flex_col()
        .gap(px(6.0))
        .child(text_field(
            move || local.model_edit_context.get(),
            "128000",
            true,
            false,
            true,
            None,
            theme,
            move |v| local.model_edit_context.set(v),
        ))
        .child(preset_chips_row(
            CONTEXT_PRESETS,
            local.model_edit_context,
            theme,
        ));

    let out_col = view()
        .w_full()
        .flex_col()
        .gap(px(6.0))
        .child(text_field(
            move || local.model_edit_output.get(),
            "8192",
            true,
            false,
            true,
            None,
            theme,
            move |v| local.model_edit_output.set(v),
        ))
        .child(preset_chips_row(
            OUTPUT_PRESETS,
            local.model_edit_output,
            theme,
        ));

    // Capability suggestions (adopt one / adopt all)
    let suggestions_el = (!model.suggestions.is_empty()).then(|| {
        let b_all = bridge.clone();
        let pid_all = profile_id.clone();
        let mid_all = model.id.clone();
        let mut sbox = view()
            .w_full()
            .p(px(10.0))
            .rounded(px(9.0))
            .bg(theme.tinted_surface(theme.info))
            .flex_col()
            .gap(px(6.0))
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        text(locale.tr(
                            "Detected capability suggestions",
                            "检测到的能力建议",
                            "偵測到的能力建議",
                        ))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.info),
                    )
                    .child(ghost_btn(
                        locale.tr("Adopt all", "全部采纳", "全部採納"),
                        None,
                        false,
                        busy,
                        24.0,
                        theme,
                        move || {
                            b_all.send(ManagementCommand::AdoptProviderModelSuggestion {
                                profile_id: pid_all.clone(),
                                model_id: mid_all.clone(),
                                field_key: None,
                            });
                        },
                    )),
            );

        for sug in &model.suggestions {
            let b_one = bridge.clone();
            let pid_one = profile_id.clone();
            let mid_one = model.id.clone();
            let fkey = sug.field_key.clone();
            sbox = sbox.child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        text(format!("{}: {}", sug.label, sug.summary))
                            .text_size(px(11.5))
                            .text_color(theme.fg)
                            .truncate(),
                    )
                    .child(secondary_btn(
                        locale.tr("Adopt", "采纳", "採納"),
                        None,
                        busy,
                        true,
                        24.0,
                        theme,
                        move || {
                            b_one.send(ManagementCommand::AdoptProviderModelSuggestion {
                                profile_id: pid_one.clone(),
                                model_id: mid_one.clone(),
                                field_key: Some(fkey.clone()),
                            });
                        },
                    )),
            );
        }
        sbox.into_element()
    });

    // Footer: Delete + Cancel + Save
    let b_del = bridge.clone();
    let pid_del = profile_id.clone();
    let mid_del = model.id.clone();

    let b_save = bridge;
    let pid_save = profile_id;
    let mid_save = model.id.clone();

    let footer = view()
        .w_full()
        .pt(px(4.0))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(danger_btn(
            locale.tr("Delete model", "删除模型", "刪除模型"),
            Some(icons::trash()),
            false,
            busy,
            28.0,
            theme,
            move || {
                local.model_editor_target.set(None);
                b_del.send(ManagementCommand::DeleteProviderModel {
                    profile_id: pid_del.clone(),
                    model_id: mid_del.clone(),
                });
            },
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
                    28.0,
                    theme,
                    move || local.model_editor_target.set(None),
                ))
                .child(primary_btn(
                    locale.tr("Save", "保存", "儲存"),
                    None,
                    busy,
                    28.0,
                    theme,
                    move || {
                        let reasoning = local.model_edit_reasoning.get_untracked();
                        let efforts_text = if reasoning == Some(false) {
                            String::new()
                        } else {
                            local
                                .model_edit_efforts_text
                                .get_untracked()
                                .trim()
                                .to_string()
                        };
                        let efforts = if reasoning == Some(false) {
                            Vec::new()
                        } else {
                            let from_text = parse_efforts_csv(&efforts_text);
                            if from_text.is_empty() {
                                local.model_edit_efforts.get_untracked()
                            } else {
                                from_text
                            }
                        };
                        let ctx = match parse_optional_positive_u64(
                            &local.model_edit_context.get_untracked(),
                        ) {
                            Ok(v) => v,
                            Err(()) => {
                                local.model_edit_error.set(Some(
                                    locale
                                        .tr(
                                            "Context window must be a positive integer.",
                                            "上下文窗口必须是正整数。",
                                            "上下文視窗必須是正整數。",
                                        )
                                        .to_string(),
                                ));
                                return;
                            }
                        };
                        let out = match parse_optional_positive_u64(
                            &local.model_edit_output.get_untracked(),
                        ) {
                            Ok(v) => v,
                            Err(()) => {
                                local.model_edit_error.set(Some(
                                    locale
                                        .tr(
                                            "Max output tokens must be a positive integer.",
                                            "最大输出 token 必须是正整数。",
                                            "最大輸出 token 必須是正整數。",
                                        )
                                        .to_string(),
                                ));
                                return;
                            }
                        };
                        local.model_edit_error.set(None);
                        b_save.send(ManagementCommand::SaveProviderModelEdit(
                            ProviderModelEditSubmit {
                                profile_id: pid_save.clone(),
                                model_id: mid_save.clone(),
                                display_name: local
                                    .model_edit_display_name
                                    .get_untracked()
                                    .trim()
                                    .to_string(),
                                wire_api: local.model_edit_wire_api.get_untracked(),
                                reasoning,
                                reasoning_efforts: efforts,
                                reasoning_efforts_text: efforts_text,
                                supports_image: local.model_edit_image.get_untracked(),
                                supports_pdf: local.model_edit_pdf.get_untracked(),
                                supports_temperature: local.model_edit_temperature.get_untracked(),
                                context_tokens: ctx,
                                output_tokens: out,
                            },
                        ));
                        local.model_editor_target.set(None);
                    },
                )),
        );

    let edit_err = local.model_edit_error.get().map(|err| {
        text(err)
            .text_size(px(11.5))
            .text_color(theme.danger)
            .into_element()
    });

    tonal_tile(theme)
        .p(px(12.0))
        .gap(px(12.0))
        .child(labeled_field(
            locale.tr("Display name", "显示名称", "顯示名稱"),
            None,
            text_field(
                move || local.model_edit_display_name.get(),
                model.id.clone(),
                false,
                false,
                true,
                None,
                theme,
                move |v| local.model_edit_display_name.set(v),
            ),
            theme,
        ))
        .child(labeled_field(
            locale.tr("Wire protocol", "通信协议", "通訊協定"),
            None,
            wire_chips.into_element(),
            theme,
        ))
        .child(reasoning_col)
        .child(caps_row)
        .child(field_pair(
            labeled_field(
                locale.tr(
                    "Context window (tokens)",
                    "上下文窗口 (tokens)",
                    "上下文視窗 (tokens)",
                ),
                None,
                ctx_col.into_element(),
                theme,
            ),
            labeled_field(
                locale.tr(
                    "Max output (tokens)",
                    "最大输出 (tokens)",
                    "最大輸出 (tokens)",
                ),
                None,
                out_col.into_element(),
                theme,
            ),
        ))
        .children(suggestions_el)
        .children(edit_err)
        .child(footer)
        .into_element()
}

/// Root-layer 2-pane Fetch-and-Choose Models Modal (`Providers -> Models -> Fetch models`).
///
/// The outer [`modal_dialog`] and search input stay mounted for the open
/// session while only the filtered candidate & chosen lists update reactively,
/// preventing flicker and preserving search focus.
pub fn render_model_import_modal(
    local: ProvidersLocalState,
    locale: NshLocale,
    theme: NshTheme,
    bridge: Arc<ManagementBridge>,
) -> AnyElement {
    if !local.import_modal_open.get() {
        return view().size(px(0.0)).into_element();
    }
    let Some(initial_modal) = local.import_modal_data.get_untracked() else {
        return view().size(px(0.0)).into_element();
    };
    let pid_save = initial_modal.profile_id.clone();
    let provider_name = initial_modal.provider_name;

    let b_refetch = bridge.clone();
    let search_input = search_bar(
        local.import_modal_search,
        locale.tr(
            "Search fetched models",
            "搜索拉取到的模型",
            "搜尋拉取到的模型",
        ),
        true,
        30.0,
        theme,
        |_| {},
    );

    let reactive_panes = dynamic(move || {
        let Some(modal) = local.import_modal_data.get() else {
            return view().size(px(0.0)).into_element();
        };
        let busy = local.import_modal_busy.get();
        let query = local.import_modal_search.get().trim().to_lowercase();
        let selected = local.import_modal_selected.get();

        let filtered: Vec<_> = modal
            .candidates
            .iter()
            .filter(|c| {
                query.is_empty()
                    || c.id.to_lowercase().contains(&query)
                    || c.display_name
                        .as_deref()
                        .is_some_and(|n| n.to_lowercase().contains(&query))
            })
            .cloned()
            .collect();

        let all_filtered_ids: Vec<String> = filtered.iter().map(|c| c.id.clone()).collect();
        let new_filtered_ids: Vec<String> = filtered
            .iter()
            .filter(|c| !c.already_configured)
            .map(|c| c.id.clone())
            .collect();

        let pid_refetch = modal.profile_id.clone();
        let b_rf = b_refetch.clone();
        let action_bar = view()
            .flex_row()
            .items_center()
            .flex_wrap()
            .gap(px(4.0))
            .child(ghost_btn(
                locale.tr("Select all", "全选", "全選"),
                None,
                false,
                filtered.is_empty(),
                24.0,
                theme,
                move || {
                    let mut next = local.import_modal_selected.get_untracked();
                    for id in &all_filtered_ids {
                        next.insert(id.clone());
                    }
                    local.import_modal_selected.set(next);
                },
            ))
            .child(ghost_btn(
                locale.tr("Select new", "仅选新增", "僅選新增"),
                None,
                false,
                new_filtered_ids.is_empty(),
                24.0,
                theme,
                move || {
                    let mut next = local.import_modal_selected.get_untracked();
                    for id in &new_filtered_ids {
                        next.insert(id.clone());
                    }
                    local.import_modal_selected.set(next);
                },
            ))
            .child(ghost_btn(
                locale.tr("Clear", "清空", "清空"),
                None,
                false,
                selected.is_empty(),
                24.0,
                theme,
                move || local.import_modal_selected.set(BTreeSet::new()),
            ))
            .child(ghost_btn(
                locale.tr("Refetch", "重新拉取", "重新拉取"),
                Some(icons::refresh()),
                false,
                busy,
                24.0,
                theme,
                move || {
                    b_rf.send(ManagementCommand::FetchSharedProviderModels {
                        profile_id: pid_refetch.clone(),
                    });
                },
            ));

        let mut left_list = view().w_full().flex_col().gap(px(4.0));
        for cand in &filtered {
            let is_sel = selected.contains(&cand.id);
            let cid = cand.id.clone();
            let bg = if is_sel {
                with_alpha(theme.primary, if theme.dark { 0.20 } else { 0.12 })
            } else {
                theme.nested_tile_bg()
            };
            let mut tags = view().flex_row().items_center().flex_wrap().gap(px(4.0));
            if cand.already_configured {
                tags = tags.child(muted_pill(
                    locale.tr("Added", "已添加", "已新增"),
                    false,
                    theme,
                ));
            }
            if let Some(wire) = cand.wire_api {
                tags = tags.child(muted_pill(wire_api_short_label(wire), false, theme));
            }
            if cand.reasoning {
                tags = tags.child(status_badge(
                    locale.tr("Reasoning", "推理", "推理"),
                    theme.info,
                ));
            }
            if cand.vision {
                tags = tags.child(status_badge(
                    locale.tr("Vision", "视觉", "視覺"),
                    theme.success,
                ));
            }
            if let Some(ctx) = cand.context_tokens {
                tags = tags.child(muted_pill(format_compact_tokens(ctx), true, theme));
            }

            left_list = left_list.child(
                button()
                    .on_press(move || {
                        let mut next = local.import_modal_selected.get_untracked();
                        if !next.remove(&cid) {
                            next.insert(cid.clone());
                        }
                        local.import_modal_selected.set(next);
                    })
                    .w_full()
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(8.0))
                    .bg(bg)
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex_col()
                            .gap(px(3.0))
                            .child(
                                text(cand.id.clone())
                                    .text_size(px(12.0))
                                    .font_family(SharedString::from("monospace"))
                                    .font_weight(if is_sel {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(if is_sel { theme.primary } else { theme.fg })
                                    .truncate(),
                            )
                            .child(tags),
                    )
                    .children(is_sel.then(|| {
                        svg(icons::check())
                            .size(px(14.0))
                            .flex_shrink_0()
                            .text_color(theme.primary)
                    })),
            );
        }

        // Right pane: chosen models
        let mut chosen_list = view().w_full().flex_col().gap(px(4.0));
        if selected.is_empty() {
            chosen_list = chosen_list.child(
                text(locale.tr(
                    "Click models on the left to include them.",
                    "点击左侧模型即可加入已选列表。",
                    "點擊左側模型即可加入已選清單。",
                ))
                .text_size(px(11.5))
                .text_color(theme.fg_muted),
            );
        } else {
            for id in &selected {
                let rm_id = id.clone();
                chosen_list = chosen_list.child(
                    view()
                        .w_full()
                        .px(px(8.0))
                        .py(px(5.0))
                        .rounded(px(7.0))
                        .bg(theme.nested_tile_bg())
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            text(id.clone())
                                .text_size(px(11.5))
                                .font_family(SharedString::from("monospace"))
                                .text_color(theme.fg)
                                .truncate(),
                        )
                        .child(
                            button()
                                .on_press(move || {
                                    let mut next = local.import_modal_selected.get_untracked();
                                    next.remove(&rm_id);
                                    local.import_modal_selected.set(next);
                                })
                                .size(px(20.0))
                                .rounded(px(5.0))
                                .flex_row()
                                .items_center()
                                .justify_center()
                                .child(
                                    svg(icons::x_mark())
                                        .size(px(11.0))
                                        .text_color(theme.fg_muted),
                                ),
                        ),
                );
            }
        }

        view()
            .w_full()
            .flex_1()
            .min_h(px(0.0))
            .flex_row()
            .gap(px(12.0))
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .h_full()
                    .flex_col()
                    .gap(px(8.0))
                    .child(action_bar)
                    .child(scroll().flex_1().min_h(px(0.0)).w_full().child(left_list)),
            )
            .child(
                view()
                    .w(px(230.0))
                    .flex_shrink_0()
                    .h_full()
                    .p(px(10.0))
                    .rounded(px(10.0))
                    .bg(theme.surface_card)
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        text(locale.tr_fmt(
                            "Selected ({n})",
                            "已选择 ({n})",
                            "已選取 ({n})",
                            &[("n", selected.len().to_string())],
                        ))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .tabular_nums()
                        .text_color(theme.fg),
                    )
                    .child(scroll().flex_1().min_h(px(0.0)).w_full().child(chosen_list)),
            )
            .into_element()
    });

    let body = view()
        .w_full()
        .h(px(380.0))
        .flex_col()
        .gap(px(8.0))
        .child(search_input)
        .child(reactive_panes)
        .into_element();

    let b_close = bridge.clone();
    let b_cancel = bridge.clone();
    let b_save = bridge;

    let footer = vec![
        secondary_btn(
            locale.tr("Cancel", "取消", "取消"),
            None,
            false,
            true,
            30.0,
            theme,
            move || b_cancel.send(ManagementCommand::CloseModelImportModal),
        ),
        primary_btn(
            locale.tr("Save models", "保存所选模型", "儲存所選模型"),
            None,
            false,
            30.0,
            theme,
            move || {
                let ids: Vec<String> = local
                    .import_modal_selected
                    .get_untracked()
                    .into_iter()
                    .collect();
                b_save.send(ManagementCommand::ConfirmModelImportModal {
                    profile_id: pid_save.clone(),
                    selected_model_ids: ids,
                });
            },
        ),
    ];

    let title = locale.tr_fmt(
        "Choose models · {name}",
        "选择模型 · {name}",
        "選擇模型 · {name}",
        &[("name", provider_name)],
    );

    modal_dialog(title, 740.0, body, footer, theme, move || {
        b_close.send(ManagementCommand::CloseModelImportModal);
    })
}

fn chip_btn(
    label: String,
    active: bool,
    theme: NshTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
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
    button()
        .on_press(on_press)
        .h(px(25.0))
        .px(px(8.0))
        .rounded(px(6.0))
        .bg(bg)
        .flex_row()
        .items_center()
        .child(
            text(label)
                .text_size(px(11.0))
                .font_weight(if active {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(fg),
        )
        .into_element()
}

fn tristate_cap(
    label: &'static str,
    sig: Signal<Option<bool>>,
    locale: NshLocale,
    theme: NshTheme,
) -> AnyElement {
    let cur = sig.get();
    let idx = match cur {
        None => 0,
        Some(true) => 1,
        Some(false) => 2,
    };
    view()
        .flex_col()
        .gap(px(4.0))
        .child(
            text(label)
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg_secondary),
        )
        .child(segmented_control(
            vec![
                SegmentItem::text(locale.tr("Auto", "自动", "自動")),
                SegmentItem::text(locale.tr("Yes", "支持", "支援")),
                SegmentItem::text(locale.tr("No", "不支持", "不支援")),
            ],
            idx,
            true,
            26.0,
            false,
            theme,
            move |picked| match picked {
                0 => sig.set(None),
                1 => sig.set(Some(true)),
                _ => sig.set(Some(false)),
            },
        ))
        .into_element()
}

fn preset_chips_row(
    presets: &[(u64, &str)],
    target: Signal<String>,
    theme: NshTheme,
) -> AnyElement {
    let cur = target.get();
    let mut row = view().flex_row().items_center().flex_wrap().gap(px(4.0));
    for (val, label) in presets {
        let val_str = val.to_string();
        let active = cur.trim() == val_str;
        row = row.child(chip_btn((*label).to_string(), active, theme, move || {
            target.set(val_str.clone());
        }));
    }
    row.into_element()
}

pub(crate) fn parse_optional_positive_u64(raw: &str) -> Result<Option<u64>, ()> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    match trimmed.parse::<u64>() {
        Ok(v) if v > 0 => Ok(Some(v)),
        _ => Err(()),
    }
}

pub(crate) fn parse_efforts_csv(raw: &str) -> Vec<ProviderReasoningEffortLevel> {
    let mut out = Vec::new();
    for tok in raw.split([',', ';', ' ']) {
        let base = tok.split('=').next().unwrap_or(tok).trim().to_lowercase();
        let level = match base.as_str() {
            "off" | "none" => Some(ProviderReasoningEffortLevel::Off),
            "minimal" | "min" => Some(ProviderReasoningEffortLevel::Minimal),
            "low" => Some(ProviderReasoningEffortLevel::Low),
            "medium" | "med" => Some(ProviderReasoningEffortLevel::Medium),
            "high" => Some(ProviderReasoningEffortLevel::High),
            "xhigh" | "extra_high" => Some(ProviderReasoningEffortLevel::Xhigh),
            "max" => Some(ProviderReasoningEffortLevel::Max),
            _ => None,
        };
        if let Some(l) = level
            && !out.contains(&l)
        {
            out.push(l);
        }
    }
    out
}
