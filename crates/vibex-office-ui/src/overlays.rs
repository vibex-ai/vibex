//! Contextual Office overlays, banners, and popovers:
//! - Selection Action Capsule (`Quote to chat` + `Ask Agent to edit` inline input)
//! - Find in Document bar (`Cmd/Ctrl+F`)
//! - External Disk Conflict banner (`Reload from disk` / `Keep current changes`)
//! - Lossless `EditRefusal` banner (`Save as comment` / `Open in system app`)
//! - Font Substitution transparency popover
//! - `More` overflow menu overlay (zero trailing ellipses)

use std::sync::Arc;

use nsh_base::{button, input};
use nsh_core::prelude::*;
use vibex_core::{
    OfficeAccessMode, OfficeCreateKind, OfficeDocumentSnapshot, OfficeEditOperation,
    OfficeEngineFamily, OfficeExportFormat, OfficeFormatSummary,
};
use vibex_nsh_ui::{
    anchored_menu_overlay, ghost_btn, icon_btn, icons, outline_action_btn, primary_btn,
    secondary_btn,
};

use crate::{
    bridge::{OfficeActiveSelection, OfficeBridge, OfficeUiCommand, OfficeUiSnapshot},
    theme::OfficeTheme,
};

#[allow(clippy::too_many_arguments)]
pub fn render_selection_capsule(
    snap: &OfficeUiSnapshot,
    selection: &OfficeActiveSelection,
    inline_edit_open: Signal<bool>,
    inline_edit_draft: Signal<String>,
    ask_agent_open: Signal<bool>,
    ask_agent_draft: Signal<String>,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;
    let anchor = selection.anchor.clone();
    let label = selection.label.clone();
    let can_edit_in_place = selection.editable
        && snap
            .document
            .as_ref()
            .is_some_and(|d| d.access_mode.allows_in_place_save());
    let engine = snap.document.as_ref().map(|d| d.engine);

    let b_quote = Arc::clone(&bridge);
    let anchor_quote = anchor.clone();

    let b_clear = Arc::clone(&bridge);
    let is_asking = ask_agent_open.get();
    let is_editing = inline_edit_open.get();
    let is_checkbox_sdt = anchor.starts_with("sdt:")
        && matches!(selection.formula_or_raw.as_deref(), Some("[x]" | "[ ]"));

    let mut row = view()
        .w_full()
        .px(px(12.0))
        .py(px(7.0))
        .rounded(px(9.0))
        .bg(base.surface_elevated)
        .border_1()
        .border_color(theme.selection_border)
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .min_w(px(0.0))
                .flex_1()
                .child(
                    text(format!("#{anchor}"))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .font_family(SharedString::from("monospace"))
                        .text_color(base.primary)
                        .flex_shrink_0(),
                )
                .child(
                    text(label)
                        .text_size(px(12.0))
                        .text_color(base.fg_secondary)
                        .truncate(),
                ),
        );

    let mut actions = view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .flex_shrink_0();

    if can_edit_in_place && engine != Some(OfficeEngineFamily::Xlsx) {
        if is_checkbox_sdt {
            let currently_checked = selection.formula_or_raw.as_deref() == Some("[x]");
            if let Some(ctrl_idx) = anchor
                .strip_prefix("sdt:")
                .and_then(|s| s.parse::<usize>().ok())
            {
                let b_chk = Arc::clone(&bridge);
                actions = actions.child(primary_btn(
                    if currently_checked {
                        locale.tr("Uncheck", "取消勾选", "取消勾選")
                    } else {
                        locale.tr("Check", "勾选", "勾選")
                    },
                    Some(icons::check_circle()),
                    snap.busy,
                    26.0,
                    base,
                    move || {
                        b_chk.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::DocxSetCheckbox {
                                control_index: ctrl_idx,
                                checked: !currently_checked,
                            },
                        ]));
                    },
                ));
            }
        } else {
            let seed_text = selection.formula_or_raw.clone().unwrap_or_default();
            actions = actions.child(ghost_btn(
                locale.tr("Edit text", "编辑文本", "編輯文字"),
                Some(icons::pencil()),
                is_editing,
                false,
                26.0,
                base,
                move || {
                    let next = !inline_edit_open.get_untracked();
                    if next {
                        ask_agent_open.set(false);
                        inline_edit_draft.set(seed_text.clone());
                    }
                    inline_edit_open.set(next);
                },
            ));
        }

        if anchor.starts_with("sdt:") {
            let b_prev_f = Arc::clone(&bridge);
            let b_next_f = Arc::clone(&bridge);
            actions = actions
                .child(icon_btn(
                    icons::chevron_left(),
                    24.0,
                    13.0,
                    base.fg_secondary,
                    false,
                    base,
                    move || b_prev_f.send(OfficeUiCommand::StepFormField { forward: false }),
                ))
                .child(icon_btn(
                    icons::chevron_right(),
                    24.0,
                    13.0,
                    base.fg_secondary,
                    false,
                    base,
                    move || b_next_f.send(OfficeUiCommand::StepFormField { forward: true }),
                ));
        }
    }

    actions = actions
        .child(outline_action_btn(
            locale.tr("Quote to chat", "引用到对话", "引用到對話"),
            Some(icons::message_circle()),
            false,
            26.0,
            base,
            move || {
                b_quote.send(OfficeUiCommand::QuoteSelectionToChat {
                    anchor: anchor_quote.clone(),
                });
            },
        ))
        .child(ghost_btn(
            locale.tr("Ask Agent to edit", "让 Agent 修改", "讓 Agent 修改"),
            Some(icons::sparkles()),
            is_asking,
            false,
            26.0,
            base,
            move || {
                let next = !ask_agent_open.get_untracked();
                if next {
                    inline_edit_open.set(false);
                }
                ask_agent_open.set(next);
            },
        ))
        .child(icon_btn(
            icons::x_mark(),
            24.0,
            13.0,
            base.fg_muted,
            false,
            base,
            move || {
                ask_agent_open.set(false);
                inline_edit_open.set(false);
                b_clear.send(OfficeUiCommand::ClearSelection);
            },
        ));
    row = row.child(actions);

    if !is_asking && !(is_editing && can_edit_in_place) {
        return row.into_element();
    }

    let mut stack = view().w_full().flex_col().gap(px(6.0)).child(row);

    if is_editing && can_edit_in_place {
        stack = stack.child(render_inline_anchor_editor(
            snap,
            &anchor,
            engine,
            inline_edit_open,
            inline_edit_draft,
            theme,
            Arc::clone(&bridge),
        ));
    }

    if is_asking {
        let b_submit = Arc::clone(&bridge);
        let anchor_submit = anchor.clone();
        let b_btn_submit = bridge;
        let anchor_btn = anchor;

        let prompt_row = view()
            .w_full()
            .px(px(10.0))
            .py(px(6.0))
            .rounded(px(8.0))
            .bg(base.card_surface)
            .border_1()
            .border_color(base.control_border)
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(
                input()
                    .value(move || ask_agent_draft.get())
                    .placeholder(locale.tr(
                        "Describe how Agent should update this selection",
                        "输入针对当前选中区域的修改要求，按 Enter 发送",
                        "輸入針對目前選取區域的修改要求，按 Enter 傳送",
                    ))
                    .placeholder_color(base.fg_muted)
                    .caret_color(base.primary)
                    .text_size(px(12.0))
                    .text_color(base.fg)
                    .auto_focus(true)
                    .flex_1()
                    .on_change(move |v: &str| ask_agent_draft.set(v.to_owned()))
                    .on_key_press(move |key: &str| {
                        if key == "Escape" {
                            ask_agent_open.set(false);
                        }
                    })
                    .on_submit(move |v: &str| {
                        let trimmed = v.trim().to_owned();
                        if !trimmed.is_empty() {
                            b_submit.send(OfficeUiCommand::AskAgentToEdit {
                                anchor: anchor_submit.clone(),
                                instruction: trimmed,
                            });
                            ask_agent_draft.set(String::new());
                            ask_agent_open.set(false);
                        }
                    }),
            )
            .child(primary_btn(
                locale.tr("Send", "发送", "傳送"),
                Some(icons::sparkles()),
                false,
                26.0,
                base,
                move || {
                    let trimmed = ask_agent_draft.get_untracked().trim().to_owned();
                    if !trimmed.is_empty() {
                        b_btn_submit.send(OfficeUiCommand::AskAgentToEdit {
                            anchor: anchor_btn.clone(),
                            instruction: trimmed,
                        });
                        ask_agent_draft.set(String::new());
                        ask_agent_open.set(false);
                    }
                },
            ));
        stack = stack.child(prompt_row);
    }

    stack.into_element()
}

fn build_anchor_text_edit_op(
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

fn render_inline_anchor_editor(
    snap: &OfficeUiSnapshot,
    anchor: &str,
    engine: Option<OfficeEngineFamily>,
    inline_edit_open: Signal<bool>,
    inline_edit_draft: Signal<String>,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;
    let anchor_owned = anchor.to_owned();

    let mut card = view()
        .w_full()
        .px(px(10.0))
        .py(px(8.0))
        .rounded(px(8.0))
        .bg(base.card_surface)
        .border_1()
        .border_color(theme.selection_border)
        .flex_col()
        .gap(px(6.0));

    let is_docx_para = engine == Some(OfficeEngineFamily::Docx)
        && (anchor.starts_with("para:") || anchor.starts_with('p'));
    if is_docx_para {
        let mut style_bar = view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(6.0));
        let mut styles_left = view().flex_row().items_center().gap(px(4.0));
        for (style_id, label) in [
            ("Normal", locale.tr("Normal", "正文", "內文")),
            ("Heading1", "H1"),
            ("Heading2", "H2"),
            ("Heading3", "H3"),
            ("Title", locale.tr("Title", "标题", "標題")),
            ("Quote", locale.tr("Quote", "引用", "引言")),
        ] {
            let b_style = Arc::clone(&bridge);
            let a_style = anchor_owned.clone();
            let sid = style_id.to_owned();
            styles_left = styles_left.child(
                button()
                    .on_press(move || {
                        b_style.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::DocxSetParagraphStyle {
                                anchor: a_style.clone(),
                                style_id: sid.clone(),
                            },
                        ]));
                    })
                    .h(px(22.0))
                    .px(px(7.0))
                    .rounded(px(5.0))
                    .bg(base.tile_surface)
                    .hover(move |s| s.bg(base.surface_hover))
                    .flex_row()
                    .items_center()
                    .child(
                        text(label)
                            .text_size(px(11.0))
                            .text_color(base.fg_secondary),
                    ),
            );
        }
        let b_ins = Arc::clone(&bridge);
        let a_ins = anchor_owned.clone();
        style_bar = style_bar.child(styles_left).child(ghost_btn(
            locale.tr("Insert paragraph below", "下方插入段落", "下方插入段落"),
            Some(icons::plus()),
            false,
            snap.busy,
            22.0,
            base,
            move || {
                let text_val = inline_edit_draft.get_untracked();
                let payload = if text_val.trim().is_empty() {
                    "New paragraph".to_owned()
                } else {
                    text_val
                };
                b_ins.send(OfficeUiCommand::ApplyEdits(vec![
                    OfficeEditOperation::DocxInsertParagraph {
                        after_anchor: a_ins.clone(),
                        text: payload,
                        style_id: None,
                    },
                ]));
                inline_edit_open.set(false);
            },
        ));
        card = card.child(style_bar);
    }

    let b_enter = Arc::clone(&bridge);
    let a_enter = anchor_owned.clone();
    let b_save = Arc::clone(&bridge);
    let a_save = anchor_owned.clone();

    let mut editor_row = view()
        .w_full()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(
            input()
                .value(move || inline_edit_draft.get())
                .placeholder(locale.tr(
                    "Edit content directly (Enter to apply, Esc to cancel)",
                    "直接输入文本修改（按 Enter 应用，Esc 取消）",
                    "直接輸入文字修改（按 Enter 套用，Esc 取消）",
                ))
                .placeholder_color(base.fg_muted)
                .caret_color(base.primary)
                .text_size(px(12.5))
                .text_color(base.fg)
                .auto_focus(true)
                .flex_1()
                .on_change(move |v: &str| inline_edit_draft.set(v.to_owned()))
                .on_key_press(move |key: &str| {
                    if key == "Escape" {
                        inline_edit_open.set(false);
                    }
                })
                .on_submit(move |v: &str| {
                    if let Some(op) = build_anchor_text_edit_op(&a_enter, engine, v.to_owned()) {
                        b_enter.send(OfficeUiCommand::ApplyEdits(vec![op]));
                        inline_edit_open.set(false);
                    }
                }),
        )
        .child(primary_btn(
            locale.tr("Apply", "应用", "套用"),
            Some(icons::check()),
            snap.busy,
            26.0,
            base,
            move || {
                let current = inline_edit_draft.get_untracked();
                if let Some(op) = build_anchor_text_edit_op(&a_save, engine, current) {
                    b_save.send(OfficeUiCommand::ApplyEdits(vec![op]));
                    inline_edit_open.set(false);
                }
            },
        ));

    if engine == Some(OfficeEngineFamily::Pptx)
        && let Some(rest) = anchor_owned.strip_prefix("slide-")
    {
        let slide_num_s = rest.split('/').next().unwrap_or(rest);
        if let Ok(slide_num) = slide_num_s.parse::<usize>()
            && slide_num >= 1
        {
            let slide_idx = slide_num - 1;
            let b_cmt = bridge;
            editor_row = editor_row.child(secondary_btn(
                locale.tr("Add comment", "添加批注", "新增註解"),
                Some(icons::message_circle()),
                snap.busy,
                false,
                26.0,
                base,
                move || {
                    let note = inline_edit_draft.get_untracked().trim().to_owned();
                    if !note.is_empty() {
                        b_cmt.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::PptxAddComment {
                                slide_index: slide_idx,
                                author: "User".to_owned(),
                                text: note,
                            },
                        ]));
                        inline_edit_open.set(false);
                    }
                },
            ));
        }
    }

    card.child(editor_row).into_element()
}

pub fn render_find_bar(
    snap: &OfficeUiSnapshot,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;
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
    let b_close = Arc::clone(&bridge);
    let cur_query = snap.search_query.clone();

    view()
        .w_full()
        .h(px(34.0))
        .px(px(12.0))
        .flex_shrink_0()
        .bg(base.card_surface)
        .border_b_1()
        .border_color(base.divider_border)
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
        ))
        .child(icon_btn(
            icons::x_mark(),
            24.0,
            13.0,
            base.fg_muted,
            false,
            base,
            move || b_close.send(OfficeUiCommand::SetFindOpen(false)),
        ))
        .into_element()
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
                        "磁盘文件已在外部更新，当前会话存在未保存修改或待审阅提案。",
                        "磁碟檔案已在外部更新，目前工作階段存在未儲存修改或待審閱提案。",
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
                    locale.tr("Save as comment", "改存为批注", "改存為註解"),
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
        212.0,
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
