//! Contextual Office floating popovers, menus, and safety banners:
//! - Place Jump Menu (`place_anchor` dropdown for slides, worksheets, or chapters)
//! - Floating AI Co-Authoring Popover above the bottom dock (zero raw `#anchor` noise)
//! - Floating Quick Review-Note Popover above the bottom dock
//! - Find in Document bar (`Cmd/Ctrl+F`)
//! - External Disk Conflict & Lossless `EditRefusal` banners
//! - Font Substitution transparency popover & `More` overflow menu

use std::sync::Arc;

use nsh_base::{button, input};
use nsh_core::prelude::*;
use vibex_core::{
    OfficeAccessMode, OfficeCreateKind, OfficeDocumentSnapshot, OfficeEditOperation,
    OfficeEngineFamily, OfficeExportFormat, OfficeFormatSummary, OfficeOutlineNodeKind,
};
use vibex_nsh_ui::{
    anchored_menu_overlay, icon_btn, icons, outline_action_btn, primary_btn, secondary_btn,
};

use crate::{
    bridge::{OfficeBridge, OfficeUiCommand, OfficeUiSnapshot, clean_human_label},
    review_drawer::default_note_anchor,
    theme::OfficeTheme,
};

/// Maps a document/slide/table anchor and edited text into the corresponding
/// lossless [`OfficeEditOperation`].
pub(crate) fn build_anchor_text_edit_op(
    anchor: &str,
    engine: Option<OfficeEngineFamily>,
    new_text: String,
) -> Option<OfficeEditOperation> {
    match engine {
        Some(OfficeEngineFamily::Docx) => {
            if let Some(ctrl_idx) = anchor
                .strip_prefix("sdt:")
                .and_then(|s| s.parse::<usize>().ok())
            {
                Some(OfficeEditOperation::DocxSetContentControlText {
                    control_index: ctrl_idx,
                    text: new_text,
                })
            } else if let Some(pid) = anchor.strip_prefix("para:") {
                Some(OfficeEditOperation::DocxReplaceParagraphById {
                    paragraph_id: pid.to_owned(),
                    text: new_text,
                })
            } else {
                anchor
                    .strip_prefix('p')
                    .and_then(|s| s.parse::<usize>().ok())
                    .map(|p_idx| OfficeEditOperation::DocxReplaceParagraphText {
                        paragraph_index: p_idx,
                        text: new_text,
                    })
            }
        }
        Some(OfficeEngineFamily::Pptx) => {
            let rest = anchor.strip_prefix("slide-")?;
            let (slide_num_s, sub) = rest.split_once('/')?;
            let slide_index = slide_num_s.parse::<usize>().ok()?.checked_sub(1)?;
            if sub == "notes" {
                Some(OfficeEditOperation::PptxSetSlideNotes {
                    slide_index,
                    text: new_text,
                })
            } else {
                let shape_id = sub.strip_prefix("shape-").unwrap_or(sub).to_owned();
                let paragraphs = new_text.split('\n').map(str::to_owned).collect::<Vec<_>>();
                Some(OfficeEditOperation::PptxReplaceShapeText {
                    slide_index,
                    shape_id,
                    paragraphs,
                })
            }
        }
        _ => None,
    }
}

/// Anchored place-jump menu attached to the top-left Unified Nav + Jump Capsule.
pub fn render_place_jump_popover(
    snap: &OfficeUiSnapshot,
    doc: &OfficeDocumentSnapshot,
    anchor: &ElementRef,
    place_open: Signal<bool>,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;
    let mut list = view().w_full().max_h(px(320.0)).flex_col().gap(px(2.0));

    match &doc.summary {
        OfficeFormatSummary::Pptx(pptx) => {
            for slide in &pptx.slides {
                let idx = slide.index;
                let active = snap.active_page_or_slide == idx;
                let title = slide
                    .title
                    .clone()
                    .filter(|t| !t.trim().is_empty())
                    .unwrap_or_else(|| {
                        locale.tr_fmt(
                            "Slide {n}",
                            "第 {n} 页幻灯片",
                            "第 {n} 頁投影片",
                            &[("n", format!("{:02}", idx + 1))],
                        )
                    });
                let b = Arc::clone(&bridge);
                list = list.child(jump_row(
                    format!("{:02}", idx + 1),
                    title,
                    active,
                    theme,
                    move || {
                        place_open.set(false);
                        b.send(OfficeUiCommand::SelectPageOrSlide(idx));
                    },
                ));
            }
        }
        OfficeFormatSummary::Xlsx(xlsx) => {
            for sheet in &xlsx.sheets {
                let idx = sheet.index;
                let active = snap.active_sheet_index == idx;
                let b = Arc::clone(&bridge);
                list = list.child(jump_row(
                    format!("{:02}", idx + 1),
                    format!("{} ({}×{})", sheet.name, sheet.total_rows, sheet.total_cols),
                    active,
                    theme,
                    move || {
                        place_open.set(false);
                        b.send(OfficeUiCommand::SelectSheet(idx));
                    },
                ));
            }
        }
        OfficeFormatSummary::Ods(ods) => {
            for (idx, name) in ods.sheet_names.iter().enumerate() {
                let active = snap.active_sheet_index == idx;
                let b = Arc::clone(&bridge);
                list = list.child(jump_row(
                    format!("{:02}", idx + 1),
                    name.clone(),
                    active,
                    theme,
                    move || {
                        place_open.set(false);
                        b.send(OfficeUiCommand::SelectSheet(idx));
                    },
                ));
            }
        }
        _ => {
            if let Some(outline) = snap.outline.as_ref() {
                let chapters: Vec<_> = outline
                    .items
                    .iter()
                    .filter(|n| {
                        matches!(
                            n.kind,
                            OfficeOutlineNodeKind::Heading | OfficeOutlineNodeKind::Table
                        )
                    })
                    .take(24)
                    .collect();
                if chapters.is_empty() {
                    list = list.child(
                        view().p(px(8.0)).child(
                            text(locale.tr(
                                "No chapter headings",
                                "当前文档无显式章节标题",
                                "目前文件無顯式章節標題",
                            ))
                            .text_size(px(11.5))
                            .text_color(base.fg_muted),
                        ),
                    );
                } else {
                    for (i, node) in chapters.into_iter().enumerate() {
                        let a = node.anchor.clone();
                        let active = snap
                            .selection
                            .as_ref()
                            .is_some_and(|s| s.anchor == node.anchor);
                        let label = clean_human_label(&node.label, &node.anchor, locale);
                        let b = Arc::clone(&bridge);
                        list = list.child(jump_row(
                            format!("§{}", i + 1),
                            label,
                            active,
                            theme,
                            move || {
                                place_open.set(false);
                                b.send(OfficeUiCommand::SelectOutlineAnchor(a.clone()));
                            },
                        ));
                    }
                }
            }
        }
    }

    anchored_menu_overlay(
        anchor,
        248.0,
        base,
        move || place_open.set(false),
        scroll()
            .w_full()
            .max_h(px(320.0))
            .child(list)
            .into_element(),
    )
}

fn jump_row(
    prefix: String,
    title: String,
    active: bool,
    theme: OfficeTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let base = theme.base;
    button()
        .on_press(on_press)
        .w_full()
        .h(px(28.0))
        .px(px(8.0))
        .rounded(px(7.0))
        .bg(if active {
            theme.selection_wash
        } else {
            rgba(0x00000000).into()
        })
        .hover(move |s| s.bg(base.surface_hover))
        .flex_row()
        .items_center()
        .gap(px(7.0))
        .child(
            text(prefix)
                .text_size(px(10.5))
                .tabular_nums()
                .font_family(SharedString::from("monospace"))
                .text_color(if active { base.primary } else { base.fg_muted })
                .flex_shrink_0(),
        )
        .child(
            text(title)
                .text_size(px(12.0))
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(base.fg)
                .truncate(),
        )
        .into_element()
}

/// Floating AI Co-Authoring Popover anchored above the bottom floating dock.
pub fn render_floating_ai_popover(
    snap: &OfficeUiSnapshot,
    doc: &OfficeDocumentSnapshot,
    ai_popover_open: Signal<bool>,
    ai_prompt_draft: Signal<String>,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;
    let scope_label = snap.human_selection_scope();
    let target_anchor = default_note_anchor(snap, doc);

    let quick_presets: [(&str, &str); 3] = match doc.engine {
        OfficeEngineFamily::Pptx => [
            (
                locale.tr("Sharpen copy", "精炼幻灯片表达", "精煉投影片表達"),
                locale.tr(
                    "Refine the current slide copy to highlight the core strategic takeaway while preserving the existing layout hierarchy.",
                    "请精炼当前幻灯片文案，突出核心战略论点并保持原有版式层次。",
                    "請精煉目前投影片文案，突顯核心策略論點並保留原有版面層次。",
                ),
            ),
            (
                locale.tr("Executive bullets", "提炼管理层要点", "提煉管理層要點"),
                locale.tr(
                    "Reorganize the current slide into 3 concise, decision-oriented executive bullets.",
                    "请将当前页内容重组为 3 条高密度管理决策要点。",
                    "請將目前頁內容重組為 3 條高密度管理決策要點。",
                ),
            ),
            (
                locale.tr("Draft speaker notes", "补全演讲备注", "補全講者備忘稿"),
                locale.tr(
                    "Draft natural, professional speaker notes for the current slide.",
                    "请根据当前幻灯片内容生成自然专业的演讲者串词备注。",
                    "請根據目前投影片內容產生自然專業的講者串詞備忘稿。",
                ),
            ),
        ],
        OfficeEngineFamily::Xlsx | OfficeEngineFamily::OdsReadOnly => [
            (
                locale.tr("Write formula", "生成汇总公式", "產生彙總公式"),
                locale.tr(
                    "Write lossless summary or statistical formulas for the current selection and recalculate.",
                    "请为当前选区编写无损统计/汇总公式并实时重算。",
                    "請為目前選取範圍撰寫無損統計／彙總公式並即時重算。",
                ),
            ),
            (
                locale.tr("Spot anomalies", "排查异常数据", "排查異常資料"),
                locale.tr(
                    "Analyze the value distribution in the current worksheet selection and flag potential anomalies.",
                    "请分析当前工作表选区的数值分布与潜在异常项。",
                    "請分析目前工作表選取範圍的數值分布與潛在異常項目。",
                ),
            ),
            (
                locale.tr(
                    "Clean formatting",
                    "规范数值与表头格式",
                    "規範數值與表頭格式",
                ),
                locale.tr(
                    "Standardize header styles, currency/thousand separators, and alignment in the current table range.",
                    "请规范当前表格区域的表头样式、货币千分位与对齐方式。",
                    "請規範目前表格區域的標題樣式、貨幣千分位與對齊方式。",
                ),
            ),
        ],
        _ => [
            (
                locale.tr("Polish tone", "专业润色措辞", "專業潤飾措辭"),
                locale.tr(
                    "Polish the wording of the current paragraph while keeping the original meaning and formatting structure intact.",
                    "请在保持原意与格式结构不变的前提下润色当前段落表述。",
                    "請在保持原意與格式結構不變的前提下潤飾目前段落表述。",
                ),
            ),
            (
                locale.tr("Tighten length", "压缩精简篇幅", "壓縮精簡篇幅"),
                locale.tr(
                    "Tighten the current content by about 30% while keeping key constraints and execution details.",
                    "请将当前内容精简 30%，保留关键约束与执行细节。",
                    "請將目前內容精簡 30%，保留關鍵限制與執行細節。",
                ),
            ),
            (
                locale.tr("Check consistency", "审查前后一致性", "審查前後一致性"),
                locale.tr(
                    "Check the current section for contradictions or omissions in terminology, numbers, and context.",
                    "请检查当前章节术语、数据与上下文是否存在矛盾或遗漏。",
                    "請檢查目前章節術語、數據與上下文是否存在矛盾或遺漏。",
                ),
            ),
        ],
    };

    let mut chips_row = view().w_full().flex_row().flex_wrap().gap(px(5.0));
    for (chip_title, chip_prompt) in quick_presets {
        let b_preset = Arc::clone(&bridge);
        let a_preset = target_anchor.clone();
        let prompt_str = chip_prompt.to_owned();
        chips_row = chips_row.child(
            button()
                .on_press(move || {
                    b_preset.send(OfficeUiCommand::AskAgentToEdit {
                        anchor: a_preset.clone(),
                        instruction: prompt_str.clone(),
                    });
                    ai_popover_open.set(false);
                })
                .h(px(24.0))
                .px(px(9.0))
                .rounded(px(7.0))
                .bg(theme.sub_well_bg)
                .border_1()
                .border_color(base.card_border)
                .hover(move |s| s.bg(base.surface_hover))
                .flex_row()
                .items_center()
                .child(
                    text(chip_title)
                        .text_size(px(11.0))
                        .text_color(base.fg_secondary),
                ),
        );
    }

    let b_quote = Arc::clone(&bridge);
    let a_quote = target_anchor.clone();
    let b_enter = Arc::clone(&bridge);
    let a_enter = target_anchor.clone();
    let b_send = bridge;
    let a_send = target_anchor;

    let card = view()
        .w(px(if snap.compact_mode { 336.0 } else { 448.0 }))
        .p(px(12.0))
        .rounded(px(14.0))
        .bg(theme.island_bg)
        .border_1()
        .border_color(theme.island_rim)
        .shadow_lg()
        .flex_col()
        .gap(px(10.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            svg(icons::sparkles())
                                .size(px(13.0))
                                .flex_shrink_0()
                                .text_color(base.primary),
                        )
                        .child(
                            view()
                                .px(px(7.0))
                                .py(px(2.0))
                                .rounded(px(6.0))
                                .bg(theme.ai_pill_bg)
                                .child(
                                    text(scope_label)
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(base.primary)
                                        .truncate(),
                                ),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .child(outline_action_btn(
                            locale.tr("Quote to chat", "引用至会话", "引用至對話"),
                            Some(icons::message_circle()),
                            false,
                            24.0,
                            base,
                            move || {
                                b_quote.send(OfficeUiCommand::QuoteSelectionToChat {
                                    anchor: a_quote.clone(),
                                });
                                ai_popover_open.set(false);
                            },
                        ))
                        .child(icon_btn(
                            icons::x_mark(),
                            22.0,
                            12.0,
                            base.fg_muted,
                            false,
                            base,
                            move || ai_popover_open.set(false),
                        )),
                ),
        )
        .child(chips_row)
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(
                    view()
                        .flex_1()
                        .h(px(30.0))
                        .px(px(9.0))
                        .rounded(px(8.0))
                        .bg(base.field_bg(false))
                        .border_1()
                        .border_color(base.control_border)
                        .flex_row()
                        .items_center()
                        .child(
                            input()
                                .value(move || ai_prompt_draft.get())
                                .placeholder(locale.tr(
                                    "Describe lossless edit or analysis for this scope",
                                    "输入修改或分析要求，AI 将生成可审阅的无损提案",
                                    "輸入修改或分析要求，AI 將產生可審閱的無損提案",
                                ))
                                .placeholder_color(base.fg_muted)
                                .caret_color(base.primary)
                                .text_size(px(12.0))
                                .text_color(base.fg)
                                .auto_focus(true)
                                .w_full()
                                .on_change(move |v: &str| ai_prompt_draft.set(v.to_owned()))
                                .on_key_press(move |k: &str| {
                                    if k == "Escape" {
                                        ai_popover_open.set(false);
                                    }
                                })
                                .on_submit(move |v: &str| {
                                    let trimmed = v.trim().to_owned();
                                    if !trimmed.is_empty() {
                                        b_enter.send(OfficeUiCommand::AskAgentToEdit {
                                            anchor: a_enter.clone(),
                                            instruction: trimmed,
                                        });
                                        ai_prompt_draft.set(String::new());
                                        ai_popover_open.set(false);
                                    }
                                }),
                        ),
                )
                .child(primary_btn(
                    locale.tr("Stage proposal", "生成提案", "產生提案"),
                    Some(icons::sparkles()),
                    false,
                    30.0,
                    base,
                    move || {
                        let trimmed = ai_prompt_draft.get_untracked().trim().to_owned();
                        if !trimmed.is_empty() {
                            b_send.send(OfficeUiCommand::AskAgentToEdit {
                                anchor: a_send.clone(),
                                instruction: trimmed,
                            });
                            ai_prompt_draft.set(String::new());
                            ai_popover_open.set(false);
                        }
                    },
                )),
        );

    view()
        .absolute()
        .left(px(0.0))
        .right(px(0.0))
        .bottom(px(58.0))
        .pointer_events(PointerEvents::BoxNone)
        .flex_row()
        .justify_center()
        .child(card)
        .into_element()
}

/// Floating quick Review-Note Popover anchored above the bottom dock.
pub fn render_floating_note_popover(
    snap: &OfficeUiSnapshot,
    doc: &OfficeDocumentSnapshot,
    note_popover_open: Signal<bool>,
    note_draft: Signal<String>,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;
    let scope_label = snap.human_selection_scope();
    let target_anchor = default_note_anchor(snap, doc);

    let b_enter = Arc::clone(&bridge);
    let a_enter = target_anchor.clone();
    let l_enter = scope_label.clone();
    let b_btn = bridge;
    let a_btn = target_anchor;
    let l_btn = scope_label.clone();

    let card = view()
        .w(px(if snap.compact_mode { 324.0 } else { 400.0 }))
        .p(px(10.0))
        .rounded(px(13.0))
        .bg(theme.island_bg)
        .border_1()
        .border_color(theme.island_rim)
        .shadow_lg()
        .flex_col()
        .gap(px(8.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            svg(icons::message_square())
                                .size(px(12.5))
                                .text_color(base.warning),
                        )
                        .child(
                            text(scope_label)
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(base.fg_secondary)
                                .truncate(),
                        ),
                )
                .child(icon_btn(
                    icons::x_mark(),
                    22.0,
                    12.0,
                    base.fg_muted,
                    false,
                    base,
                    move || note_popover_open.set(false),
                )),
        )
        .child(
            view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(
                    view()
                        .flex_1()
                        .h(px(28.0))
                        .px(px(8.0))
                        .rounded(px(7.0))
                        .bg(base.field_bg(false))
                        .border_1()
                        .border_color(base.control_border)
                        .flex_row()
                        .items_center()
                        .child(
                            input()
                                .value(move || note_draft.get())
                                .placeholder(locale.tr(
                                    "Add anchored review note (Enter to pin)",
                                    "输入审阅批注（按 Enter 锚定至当前位置）",
                                    "輸入審閱註解（按 Enter 錨定至目前位置）",
                                ))
                                .placeholder_color(base.fg_muted)
                                .caret_color(base.primary)
                                .text_size(px(12.0))
                                .text_color(base.fg)
                                .auto_focus(true)
                                .w_full()
                                .on_change(move |v: &str| note_draft.set(v.to_owned()))
                                .on_key_press(move |k: &str| {
                                    if k == "Escape" {
                                        note_popover_open.set(false);
                                    }
                                })
                                .on_submit(move |v: &str| {
                                    let trimmed = v.trim().to_owned();
                                    if !trimmed.is_empty() {
                                        b_enter.send(OfficeUiCommand::AddReviewNote {
                                            anchor: a_enter.clone(),
                                            target_label: l_enter.clone(),
                                            text: trimmed,
                                        });
                                        note_draft.set(String::new());
                                        note_popover_open.set(false);
                                    }
                                }),
                        ),
                )
                .child(primary_btn(
                    locale.tr("Pin note", "记录批注", "記錄註解"),
                    Some(icons::check()),
                    false,
                    28.0,
                    base,
                    move || {
                        let trimmed = note_draft.get_untracked().trim().to_owned();
                        if !trimmed.is_empty() {
                            b_btn.send(OfficeUiCommand::AddReviewNote {
                                anchor: a_btn.clone(),
                                target_label: l_btn.clone(),
                                text: trimmed,
                            });
                            note_draft.set(String::new());
                            note_popover_open.set(false);
                        }
                    },
                )),
        );

    view()
        .absolute()
        .left(px(0.0))
        .right(px(0.0))
        .bottom(px(58.0))
        .pointer_events(PointerEvents::BoxNone)
        .flex_row()
        .justify_center()
        .child(card)
        .into_element()
}

pub fn render_find_bar(
    snap: &OfficeUiSnapshot,
    replace_open: Signal<bool>,
    replace_draft: Signal<String>,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;
    let can_replace = snap.document.as_ref().is_some_and(|d| {
        d.access_mode.allows_in_place_save()
            && matches!(
                d.engine,
                OfficeEngineFamily::Docx | OfficeEngineFamily::Xlsx | OfficeEngineFamily::Pptx
            )
    }) && snap.effective_interaction_mode()
        == crate::bridge::OfficeInteractionMode::Edit;
    let hit_count = snap
        .search_results
        .as_ref()
        .map(|s| s.hits.len())
        .unwrap_or(0);
    let hit_label = if snap.search_query.trim().is_empty() {
        String::new()
    } else if hit_count == 0 {
        locale.tr("0 matches", "无匹配", "無符合").to_owned()
    } else {
        format!(
            "{}/{}",
            (snap.active_search_hit + 1).min(hit_count),
            hit_count
        )
    };

    let b_change = Arc::clone(&bridge);
    let b_submit = Arc::clone(&bridge);
    let b_close_key = Arc::clone(&bridge);
    let b_prev = Arc::clone(&bridge);
    let b_next = Arc::clone(&bridge);
    let b_rep_one = Arc::clone(&bridge);
    let b_rep_all = Arc::clone(&bridge);
    let b_rep_enter = Arc::clone(&bridge);
    let b_rep_esc = Arc::clone(&bridge);
    let b_close = bridge;
    let cur_query = snap.search_query.clone();
    let q_for_one = cur_query.clone();
    let q_for_all = cur_query.clone();
    let q_for_enter = cur_query.clone();

    let mut find_row = view()
        .w_full()
        .h(px(34.0))
        .px(px(12.0))
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(
            svg(icons::search())
                .size(px(13.5))
                .flex_shrink_0()
                .text_color(base.fg_muted),
        )
        .child(
            input()
                .value(cur_query)
                .placeholder(locale.tr(
                    "Find in document",
                    "在文档中查找文本、单元格或幻灯片",
                    "在文件中尋找文字、儲存格或投影片",
                ))
                .placeholder_color(base.fg_muted)
                .caret_color(base.primary)
                .text_size(px(12.0))
                .text_color(base.fg)
                .auto_focus(true)
                .flex_1()
                .on_change(move |v: &str| {
                    b_change.send(OfficeUiCommand::SearchQueryChanged(v.to_owned()));
                })
                .on_key_press(move |key: &str| {
                    if key == "Escape" {
                        replace_open.set(false);
                        b_close_key.send(OfficeUiCommand::SetFindOpen(false));
                    }
                })
                .on_submit(move |_: &str| {
                    b_submit.send(OfficeUiCommand::StepSearchHit { forward: true });
                }),
        )
        .child(
            text(hit_label)
                .text_size(px(11.0))
                .tabular_nums()
                .text_color(base.fg_muted)
                .flex_shrink_0(),
        )
        .child(icon_btn(
            icons::chevron_up(),
            24.0,
            13.0,
            base.fg_secondary,
            hit_count == 0,
            base,
            move || b_prev.send(OfficeUiCommand::StepSearchHit { forward: false }),
        ))
        .child(icon_btn(
            icons::chevron_down(),
            24.0,
            13.0,
            base.fg_secondary,
            hit_count == 0,
            base,
            move || b_next.send(OfficeUiCommand::StepSearchHit { forward: true }),
        ));

    if can_replace {
        find_row = find_row.child(secondary_btn(
            locale.tr("Replace", "替换", "取代"),
            None,
            replace_open.get(),
            false,
            24.0,
            base,
            move || replace_open.set(!replace_open.get_untracked()),
        ));
    }

    find_row = find_row.child(icon_btn(
        icons::x_mark(),
        24.0,
        13.0,
        base.fg_muted,
        false,
        base,
        move || {
            replace_open.set(false);
            b_close.send(OfficeUiCommand::SetFindOpen(false));
        },
    ));

    let mut container = view()
        .w_full()
        .flex_shrink_0()
        .bg(base.card_surface)
        .border_b_1()
        .border_color(base.divider_border)
        .flex_col()
        .child(find_row);

    if can_replace && replace_open.get() {
        let query_empty = snap.search_query.is_empty();
        container = container.child(
            view()
                .w_full()
                .h(px(34.0))
                .px(px(12.0))
                .border_t_1()
                .border_color(base.divider_border)
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(
                    svg(icons::pencil())
                        .size(px(13.0))
                        .flex_shrink_0()
                        .text_color(base.fg_muted),
                )
                .child(
                    input()
                        .value(move || replace_draft.get())
                        .placeholder(locale.tr(
                            "Replace with",
                            "输入替换后的新文本（Enter 替换下一处）",
                            "輸入取代後的新文字（Enter 取代下一處）",
                        ))
                        .placeholder_color(base.fg_muted)
                        .caret_color(base.primary)
                        .text_size(px(12.0))
                        .text_color(base.fg)
                        .flex_1()
                        .on_change(move |v: &str| replace_draft.set(v.to_owned()))
                        .on_key_press(move |key: &str| {
                            if key == "Escape" {
                                replace_open.set(false);
                                b_rep_esc.send(OfficeUiCommand::SetFindOpen(false));
                            }
                        })
                        .on_submit(move |v: &str| {
                            if !q_for_enter.is_empty() {
                                b_rep_enter.send(OfficeUiCommand::ApplyEdits(vec![
                                    OfficeEditOperation::ReplaceDocumentText {
                                        query: q_for_enter.clone(),
                                        replacement: v.to_owned(),
                                        replace_all: false,
                                        match_case: false,
                                    },
                                ]));
                            }
                        }),
                )
                .child(secondary_btn(
                    locale.tr("Replace", "替换一处", "取代一處"),
                    None,
                    false,
                    query_empty,
                    24.0,
                    base,
                    move || {
                        if !q_for_one.is_empty() {
                            b_rep_one.send(OfficeUiCommand::ApplyEdits(vec![
                                OfficeEditOperation::ReplaceDocumentText {
                                    query: q_for_one.clone(),
                                    replacement: replace_draft.get_untracked(),
                                    replace_all: false,
                                    match_case: false,
                                },
                            ]));
                        }
                    },
                ))
                .child(primary_btn(
                    locale.tr("Replace all", "全部替换", "全部取代"),
                    None,
                    query_empty,
                    24.0,
                    base,
                    move || {
                        if !q_for_all.is_empty() {
                            b_rep_all.send(OfficeUiCommand::ApplyEdits(vec![
                                OfficeEditOperation::ReplaceDocumentText {
                                    query: q_for_all.clone(),
                                    replacement: replace_draft.get_untracked(),
                                    replace_all: true,
                                    match_case: false,
                                },
                            ]));
                        }
                    },
                )),
        );
    }

    container.into_element()
}

pub fn render_external_conflict_banner(
    snap: &OfficeUiSnapshot,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;
    let b_keep = Arc::clone(&bridge);
    let b_reload = bridge;

    view()
        .w_full()
        .px(px(12.0))
        .py(px(8.0))
        .flex_shrink_0()
        .bg(theme.proposal_wash)
        .border_b_1()
        .border_color(theme.proposal_border)
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .min_w(px(0.0))
                .flex_1()
                .child(
                    svg(icons::alert_triangle())
                        .size(px(14.0))
                        .flex_shrink_0()
                        .text_color(base.warning),
                )
                .child(
                    text(locale.tr(
                        "File updated on disk while local edits or proposals are open.",
                        "磁盘文件已在外部更新，当前会话存在待落盘修改或待审阅提案。",
                        "磁碟檔案已在外部更新，目前工作階段存在待落盤修改或待審閱提案。",
                    ))
                    .text_size(px(12.0))
                    .text_color(base.fg)
                    .truncate(),
                ),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .flex_shrink_0()
                .child(secondary_btn(
                    locale.tr("Keep current changes", "保留当前修改", "保留目前修改"),
                    None,
                    false,
                    false,
                    26.0,
                    base,
                    move || b_keep.send(OfficeUiCommand::KeepCurrentChanges),
                ))
                .child(primary_btn(
                    locale.tr("Reload from disk", "重新加载磁盘版本", "重新載入磁碟版本"),
                    Some(icons::refresh()),
                    false,
                    26.0,
                    base,
                    move || b_reload.send(OfficeUiCommand::ReloadFromDisk),
                )),
        )
        .into_element()
}

pub fn render_edit_refusal_banner(
    snap: &OfficeUiSnapshot,
    refusal: &vibex_core::OfficeEditRefusal,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;
    let b_comment = Arc::clone(&bridge);
    let b_sys = Arc::clone(&bridge);
    let b_dismiss = bridge;

    view()
        .w_full()
        .px(px(12.0))
        .py(px(8.0))
        .flex_shrink_0()
        .bg(theme.diff_removed_bg)
        .border_b_1()
        .border_color(base.danger)
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .min_w(px(0.0))
                .flex_1()
                .child(
                    svg(icons::shield())
                        .size(px(14.0))
                        .flex_shrink_0()
                        .text_color(base.danger),
                )
                .child(
                    text(format!("{} ({})", refusal.message, refusal.code))
                        .text_size(px(12.0))
                        .text_color(base.fg)
                        .truncate(),
                ),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .flex_shrink_0()
                .child(secondary_btn(
                    locale.tr("Pin as review note", "改存为批注", "改存為註解"),
                    Some(icons::message_circle()),
                    false,
                    false,
                    26.0,
                    base,
                    move || b_comment.send(OfficeUiCommand::SaveRefusalAsComment),
                ))
                .child(secondary_btn(
                    locale.tr("Open in system app", "系统打开", "系統開啟"),
                    Some(icons::external_link()),
                    !snap.system_open_available,
                    false,
                    26.0,
                    base,
                    move || b_sys.send(OfficeUiCommand::OpenInSystemApp),
                ))
                .child(icon_btn(
                    icons::x_mark(),
                    24.0,
                    13.0,
                    base.fg_muted,
                    false,
                    base,
                    move || b_dismiss.send(OfficeUiCommand::DismissEditRefusal),
                )),
        )
        .into_element()
}

pub fn render_more_menu_overlay(
    snap: &OfficeUiSnapshot,
    doc: &OfficeDocumentSnapshot,
    anchor: &ElementRef,
    more_open: Signal<bool>,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;

    let mut list = view().w_full().flex_col().gap(px(2.0));

    if doc.access_mode.allows_in_place_save() && doc.dirty {
        let b_save = Arc::clone(&bridge);
        list = list.child(menu_row(
            icons::check(),
            locale
                .tr("Flush to disk now", "立即落盘保存", "立即落盤儲存")
                .to_owned(),
            theme,
            move || {
                more_open.set(false);
                b_save.send(OfficeUiCommand::Save);
            },
        ));
    }

    if matches!(
        doc.access_mode,
        OfficeAccessMode::TemplateDefaultNew {
            can_unlock_in_place: true
        }
    ) {
        let b_unlock = Arc::clone(&bridge);
        list = list.child(menu_row(
            icons::pencil(),
            locale
                .tr("Edit template source", "编辑模板源文件", "編輯範本原始檔")
                .to_owned(),
            theme,
            move || {
                more_open.set(false);
                b_unlock.send(OfficeUiCommand::UnlockTemplateInPlace);
            },
        ));
    }

    if let OfficeFormatSummary::Docx(docx) = &doc.summary
        && docx.content_controls > 0
    {
        let b_form = Arc::clone(&bridge);
        let label = if snap.form_fill_highlight {
            locale.tr(
                "Hide form fields",
                "隐藏表单控件高亮",
                "隱藏表單控制項醒目提示",
            )
        } else {
            locale.tr(
                "Highlight form fields",
                "高亮可填表单控件",
                "醒目提示可填表單控制項",
            )
        };
        list = list.child(menu_row(
            icons::check_circle(),
            label.to_owned(),
            theme,
            move || {
                more_open.set(false);
                b_form.send(OfficeUiCommand::ToggleFormFillHighlight);
            },
        ));
    }

    if doc.can_export_pdf {
        let b_pdf = Arc::clone(&bridge);
        list = list.child(menu_row(
            icons::download(),
            locale.tr("Export PDF", "导出 PDF", "匯出 PDF").to_owned(),
            theme,
            move || {
                more_open.set(false);
                b_pdf.send(OfficeUiCommand::ExportArtifact(OfficeExportFormat::Pdf));
            },
        ));
    }

    if doc.engine == OfficeEngineFamily::Metafile {
        let b_png = Arc::clone(&bridge);
        list = list.child(menu_row(
            icons::download(),
            locale.tr("Export PNG", "导出 PNG", "匯出 PNG").to_owned(),
            theme,
            move || {
                more_open.set(false);
                b_png.send(OfficeUiCommand::ExportArtifact(OfficeExportFormat::Png));
            },
        ));
    } else {
        if doc.engine == OfficeEngineFamily::Pptx {
            let b_png = Arc::clone(&bridge);
            list = list.child(menu_row(
                icons::download(),
                locale
                    .tr("Export slide PNG", "导出当前页 PNG", "匯出目前頁 PNG")
                    .to_owned(),
                theme,
                move || {
                    more_open.set(false);
                    b_png.send(OfficeUiCommand::ExportArtifact(OfficeExportFormat::Png));
                },
            ));
        }
        let b_md = Arc::clone(&bridge);
        list = list.child(menu_row(
            icons::file_text(),
            locale
                .tr("Export Markdown", "导出 Markdown", "匯出 Markdown")
                .to_owned(),
            theme,
            move || {
                more_open.set(false);
                b_md.send(OfficeUiCommand::ExportArtifact(
                    OfficeExportFormat::Markdown,
                ));
            },
        ));
    }

    if doc.access_mode.allows_in_place_save() {
        let b_save_as = Arc::clone(&bridge);
        list = list.child(menu_row(
            icons::copy(),
            locale.tr("Save as", "另存为", "另存新檔").to_owned(),
            theme,
            move || {
                more_open.set(false);
                b_save_as.send(OfficeUiCommand::SaveAs);
            },
        ));
    }

    let b_verify = Arc::clone(&bridge);
    list = list.child(menu_row(
        icons::shield(),
        locale
            .tr(
                "Verify lossless integrity",
                "校验无损包结构",
                "驗證無損封裝結構",
            )
            .to_owned(),
        theme,
        move || {
            more_open.set(false);
            b_verify.send(OfficeUiCommand::VerifyIntegrity);
        },
    ));

    for (create_kind, create_label) in [
        (
            OfficeCreateKind::Docx,
            locale.tr("New Word document", "新建 Word 文档", "新增 Word 文件"),
        ),
        (
            OfficeCreateKind::Xlsx,
            locale.tr(
                "New Excel workbook",
                "新建 Excel 工作簿",
                "新增 Excel 活頁簿",
            ),
        ),
        (
            OfficeCreateKind::Pptx,
            locale.tr("New PowerPoint deck", "新建 PPT 演示文稿", "新增 PPT 簡報"),
        ),
    ] {
        let b_new = Arc::clone(&bridge);
        list = list.child(menu_row(
            icons::plus(),
            create_label.to_owned(),
            theme,
            move || {
                more_open.set(false);
                b_new.send(OfficeUiCommand::CreateBlankDocument(create_kind));
            },
        ));
    }

    if snap.system_open_available {
        let b_sys = bridge;
        list = list.child(menu_row(
            icons::external_link(),
            locale
                .tr("Open in system app", "系统打开", "系統開啟")
                .to_owned(),
            theme,
            move || {
                more_open.set(false);
                b_sys.send(OfficeUiCommand::OpenInSystemApp);
            },
        ));
    }

    anchored_menu_overlay(
        anchor,
        216.0,
        base,
        move || more_open.set(false),
        list.into_element(),
    )
}

pub fn render_font_substitution_popover(
    snap: &OfficeUiSnapshot,
    doc: &OfficeDocumentSnapshot,
    anchor: &ElementRef,
    font_popover_open: Signal<bool>,
    theme: OfficeTheme,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;

    let mut content = view()
        .w(px(300.0))
        .p(px(8.0))
        .flex_col()
        .gap(px(6.0))
        .child(
            text(locale.tr(
                "Metric-compatible font substitutions",
                "字体度量兼容替换明细",
                "字型度量相容替換明細",
            ))
            .text_size(px(12.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(base.fg),
        );

    for sub in &doc.font_substitutions {
        content = content.child(
            view()
                .w_full()
                .px(px(8.0))
                .py(px(5.0))
                .rounded(px(6.0))
                .bg(base.tile_surface)
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    text(format!("{} → {}", sub.requested, sub.used))
                        .text_size(px(11.5))
                        .font_family(SharedString::from("monospace"))
                        .text_color(base.fg)
                        .truncate(),
                )
                .child(
                    text(format!("×{}", sub.runs))
                        .text_size(px(10.5))
                        .tabular_nums()
                        .text_color(base.fg_muted)
                        .flex_shrink_0(),
                ),
        );
    }

    content = content.child(
        text(locale.tr(
            "Drop optional .ttf / .otf / .ttc packs into <VIBEX_HOME>/fonts/office/ for exact glyph rendering.",
            "可将可选字体包（.ttf / .otf / .ttc）放入 <VIBEX_HOME>/fonts/office/ 以启用原文字形渲染。",
            "可將選用字型包（.ttf / .otf / .ttc）放入 <VIBEX_HOME>/fonts/office/ 以啟用原文字形彩現。",
        ))
        .text_size(px(11.0))
        .text_color(base.fg_muted),
    );

    anchored_menu_overlay(
        anchor,
        304.0,
        base,
        move || font_popover_open.set(false),
        content.into_element(),
    )
}

fn menu_row(
    icon: nsh_core::element::ImageSrc,
    label: String,
    theme: OfficeTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let base = theme.base;
    button()
        .on_press(on_press)
        .w_full()
        .h(px(30.0))
        .px(px(10.0))
        .rounded(px(7.0))
        .hover(move |s| s.bg(base.surface_hover))
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(
            svg(icon)
                .size(px(13.5))
                .flex_shrink_0()
                .text_color(base.fg_secondary),
        )
        .child(
            text(label)
                .text_size(px(12.0))
                .text_color(base.fg)
                .truncate(),
        )
        .into_element()
}
