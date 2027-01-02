//! Bottom Concentric Floating Capsules (`status_bar.rs`):
//! - Bottom-Left (XLSX / ODS): Worksheet Switcher & Selection Quick-Sum Capsule
//! - Bottom-Center: Concentric Mode-Adaptive Tool Pod (`阅读` / `审阅` / `编辑`)
//!   with trailing tonal-accent AI Co-Authoring action
//! - Bottom-Right: Font-Substitution Trigger + Zoom Stepper Capsule (`[ − 100% + ]`)

use std::sync::Arc;

use nsh_base::{button, input};
use nsh_core::prelude::*;
use vibex_core::{
    OfficeDocumentSnapshot, OfficeDocxFlowBlock, OfficeEditOperation, OfficeEngineFamily,
    OfficeFormatSummary,
};
use vibex_nsh_ui::icons;

use crate::{
    bridge::{
        OfficeBridge, OfficeDocxViewLayout, OfficeInteractionMode, OfficeMetafileBackdrop,
        OfficePptxViewLayout, OfficeReviewFilter, OfficeUiCommand, OfficeUiSnapshot,
    },
    theme::OfficeTheme,
};

/// Floating tool-pod sub-popover mounted above the bottom-center capsule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OfficeDockPopover {
    #[default]
    None,
    DocxParagraphStyle,
    XlsxFillColor,
    XlsxNumberFormat,
    XlsxDataOps,
    XlsxFreezePanes,
    XlsxConditionalFormatting,
    XlsxSheetOps,
    PptxInsertShape,
}

#[allow(clippy::too_many_arguments)]
pub fn render_bottom_floating_dock(
    snap: &OfficeUiSnapshot,
    doc: &OfficeDocumentSnapshot,
    theme: OfficeTheme,
    dock_popover: Signal<OfficeDockPopover>,
    ai_popover_open: Signal<bool>,
    note_popover_open: Signal<bool>,
    sheet_renaming: Signal<Option<usize>>,
    sheet_rename_draft: Signal<String>,
    font_anchor: &ElementRef,
    font_popover_open: Signal<bool>,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let is_spreadsheet = matches!(
        doc.engine,
        OfficeEngineFamily::Xlsx | OfficeEngineFamily::OdsReadOnly
    );

    let left_slot: AnyElement = if is_spreadsheet && !snap.compact_mode {
        render_left_sheet_capsule(
            snap,
            doc,
            theme,
            sheet_renaming,
            sheet_rename_draft,
            Arc::clone(&bridge),
        )
    } else {
        view().w(px(1.0)).into_element()
    };

    let center_pod = render_center_tool_pod(
        snap,
        doc,
        theme,
        dock_popover,
        ai_popover_open,
        note_popover_open,
        Arc::clone(&bridge),
    );

    let right_capsule =
        render_right_scale_capsule(snap, doc, theme, font_anchor, font_popover_open, bridge);

    vibex_nsh_ui::bottom_floating_dock_frame(left_slot, center_pod, right_capsule)
}

fn render_left_sheet_capsule(
    snap: &OfficeUiSnapshot,
    doc: &OfficeDocumentSnapshot,
    theme: OfficeTheme,
    sheet_renaming: Signal<Option<usize>>,
    sheet_rename_draft: Signal<String>,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;
    let is_editing = snap.effective_interaction_mode() == OfficeInteractionMode::Edit
        && doc.access_mode.allows_in_place_save();

    let sheet_names: Vec<(usize, String)> = match &doc.summary {
        OfficeFormatSummary::Xlsx(x) => {
            x.sheets.iter().map(|s| (s.index, s.name.clone())).collect()
        }
        OfficeFormatSummary::Ods(o) => o.sheet_names.iter().cloned().enumerate().collect(),
        _ => Vec::new(),
    };
    let sheet_count = sheet_names.len();
    let active_sheet_name = sheet_names
        .iter()
        .find(|(i, _)| *i == snap.active_sheet_index)
        .map(|(_, n)| n.clone())
        .unwrap_or_default();

    let mut tabs_well = view()
        .h(px(28.0))
        .p(px(2.0))
        .rounded(px(9.0))
        .bg(theme.sub_well_bg)
        .flex_row()
        .items_center()
        .gap(px(2.0));

    let max_visible_tabs = 6usize;
    let tab_window_start = if sheet_count <= max_visible_tabs {
        0
    } else {
        snap.active_sheet_index
            .saturating_sub(max_visible_tabs / 2)
            .min(sheet_count - max_visible_tabs)
    };
    for (idx, name) in sheet_names
        .into_iter()
        .skip(tab_window_start)
        .take(max_visible_tabs)
    {
        let active = idx == snap.active_sheet_index;
        if is_editing && sheet_renaming.get() == Some(idx) {
            let b_rename = Arc::clone(&bridge);
            let orig_name = name.clone();
            tabs_well = tabs_well.child(
                view()
                    .w(px(108.0))
                    .h(px(24.0))
                    .px(px(7.0))
                    .rounded(px(7.0))
                    .bg(theme.island_bg)
                    .border_1()
                    .border_color(base.primary)
                    .flex_row()
                    .items_center()
                    .child(
                        input()
                            .value(move || sheet_rename_draft.get())
                            .placeholder("Sheet")
                            .placeholder_color(base.fg_muted)
                            .caret_color(base.primary)
                            .text_size(px(11.5))
                            .text_color(base.fg)
                            .auto_focus(true)
                            .select_text_on_focus(true)
                            .w_full()
                            .on_change(move |v: &str| sheet_rename_draft.set(v.to_owned()))
                            .on_key_press(move |k: &str| {
                                if k == "Escape" {
                                    sheet_renaming.set(None);
                                }
                            })
                            .on_submit(move |v: &str| {
                                let trimmed = v.trim().to_owned();
                                sheet_renaming.set(None);
                                if !trimmed.is_empty() && trimmed != orig_name {
                                    b_rename.send(OfficeUiCommand::ApplyEdits(vec![
                                        OfficeEditOperation::XlsxRenameSheet {
                                            sheet_index: idx,
                                            name: trimmed,
                                        },
                                    ]));
                                }
                            }),
                    ),
            );
        } else {
            let b_tab = Arc::clone(&bridge);
            let seed_name = name.clone();
            tabs_well = tabs_well.child(
                view()
                    .on_press(move |e: &PressEvent| {
                        if active && is_editing && e.clicks >= 2 {
                            sheet_rename_draft.set(seed_name.clone());
                            sheet_renaming.set(Some(idx));
                        } else {
                            sheet_renaming.set(None);
                            b_tab.send(OfficeUiCommand::SelectSheet(idx));
                        }
                    })
                    .h(px(24.0))
                    .px(px(9.0))
                    .rounded(px(7.0))
                    .bg(if active {
                        theme.island_bg
                    } else {
                        rgba(0x00000000).into()
                    })
                    .hover(move |s| if active { s } else { s.bg(base.surface_hover) })
                    .flex_row()
                    .items_center()
                    .max_w(px(110.0))
                    .child(
                        text(name)
                            .text_size(px(11.5))
                            .font_weight(if active {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if active { base.fg } else { base.fg_secondary })
                            .truncate(),
                    ),
            );
        }
    }

    if is_editing && doc.engine == OfficeEngineFamily::Xlsx {
        let cur_sheet = snap.active_sheet_index;
        let b_add = Arc::clone(&bridge);
        let b_dup = Arc::clone(&bridge);
        if sheet_count > 1 {
            let b_left = Arc::clone(&bridge);
            let b_right = Arc::clone(&bridge);
            tabs_well = tabs_well
                .child(pod_icon_btn_with_tip(
                    icons::chevron_left(),
                    locale.tr("Move sheet left", "工作表左移", "工作表左移"),
                    false,
                    snap.busy || cur_sheet == 0,
                    theme,
                    move || {
                        if cur_sheet > 0 {
                            sheet_renaming.set(None);
                            b_left.send(OfficeUiCommand::ApplyEdits(vec![
                                OfficeEditOperation::XlsxMoveSheet {
                                    from_index: cur_sheet,
                                    to_index: cur_sheet - 1,
                                },
                            ]));
                        }
                    },
                ))
                .child(pod_icon_btn_with_tip(
                    icons::chevron_right(),
                    locale.tr("Move sheet right", "工作表右移", "工作表右移"),
                    false,
                    snap.busy || cur_sheet + 1 >= sheet_count,
                    theme,
                    move || {
                        if cur_sheet + 1 < sheet_count {
                            sheet_renaming.set(None);
                            b_right.send(OfficeUiCommand::ApplyEdits(vec![
                                OfficeEditOperation::XlsxMoveSheet {
                                    from_index: cur_sheet,
                                    to_index: cur_sheet + 1,
                                },
                            ]));
                        }
                    },
                ));
        }
        tabs_well = tabs_well
            .child(pod_icon_btn_with_tip(
                icons::copy(),
                locale.tr("Duplicate sheet", "复制当前工作表", "複製目前工作表"),
                false,
                snap.busy,
                theme,
                move || {
                    sheet_renaming.set(None);
                    b_dup.send(OfficeUiCommand::ApplyEdits(vec![
                        OfficeEditOperation::XlsxDuplicateSheet {
                            sheet_index: cur_sheet,
                            new_name: None,
                        },
                    ]));
                },
            ))
            .child(pod_icon_btn_with_tip(
                icons::pencil(),
                locale.tr("Rename sheet", "重命名工作表", "重新命名工作表"),
                sheet_renaming.get() == Some(cur_sheet),
                snap.busy,
                theme,
                move || {
                    if sheet_renaming.get_untracked() == Some(cur_sheet) {
                        sheet_renaming.set(None);
                    } else {
                        sheet_rename_draft.set(active_sheet_name.clone());
                        sheet_renaming.set(Some(cur_sheet));
                    }
                },
            ))
            .child(pod_icon_btn_with_tip(
                icons::plus(),
                locale.tr("Add sheet", "新建工作表", "新增工作表"),
                false,
                snap.busy,
                theme,
                move || {
                    sheet_renaming.set(None);
                    b_add.send(OfficeUiCommand::ApplyEdits(vec![
                        OfficeEditOperation::XlsxAddSheet { name: None },
                    ]));
                },
            ));
        if sheet_count > 1 {
            let b_del = Arc::clone(&bridge);
            tabs_well = tabs_well.child(pod_icon_btn_with_tip(
                icons::trash(),
                locale.tr("Delete sheet", "删除当前工作表", "刪除目前工作表"),
                false,
                snap.busy,
                theme,
                move || {
                    sheet_renaming.set(None);
                    b_del.send(OfficeUiCommand::ApplyEdits(vec![
                        OfficeEditOperation::XlsxDeleteSheet {
                            sheet_index: cur_sheet,
                        },
                    ]));
                },
            ));
        }
    }

    let mut outer = floating_pod_shell(theme).child(tabs_well);

    if let Some(vp) = snap.xlsx_viewport.as_ref()
        && let Some(stats) = vp.selection_stats.as_ref()
        && stats.non_empty_count > 1
    {
        let summary = match (stats.sum, stats.average) {
            (Some(sum), Some(avg)) if stats.numeric_count >= 2 => format!(
                "Σ {:.2} · {} {:.2} · {} {}",
                sum,
                locale.tr("Avg", "均值", "平均"),
                avg,
                locale.tr("Cnt", "计数", "計數"),
                stats.non_empty_count
            ),
            (Some(sum), _) => format!(
                "Σ {:.2} · {} {}",
                sum,
                locale.tr("Cnt", "计数", "計數"),
                stats.non_empty_count
            ),
            _ => format!(
                "{} {}",
                locale.tr("Count", "计数", "計數"),
                stats.non_empty_count
            ),
        };
        outer = outer.child(
            view().px(px(7.0)).flex_row().items_center().child(
                text(summary)
                    .text_size(px(11.0))
                    .tabular_nums()
                    .font_family(SharedString::from("monospace"))
                    .text_color(base.fg_secondary),
            ),
        );
    }

    outer.into_element()
}

fn render_center_tool_pod(
    snap: &OfficeUiSnapshot,
    doc: &OfficeDocumentSnapshot,
    theme: OfficeTheme,
    dock_popover: Signal<OfficeDockPopover>,
    ai_popover_open: Signal<bool>,
    note_popover_open: Signal<bool>,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let mode = snap.effective_interaction_mode();

    if doc.engine == OfficeEngineFamily::Metafile {
        let mut well = sub_well(theme);
        for (bg_mode, label) in [
            (
                OfficeMetafileBackdrop::Checkerboard,
                locale.tr("Grid", "棋盘底", "棋盤底"),
            ),
            (
                OfficeMetafileBackdrop::Light,
                locale.tr("Light", "浅色底", "淺色底"),
            ),
            (
                OfficeMetafileBackdrop::Dark,
                locale.tr("Dark", "深色底", "深色底"),
            ),
        ] {
            let b_bg = Arc::clone(&bridge);
            well = well.child(pod_text_btn(
                label,
                None,
                snap.metafile_backdrop == bg_mode,
                false,
                theme,
                move || b_bg.send(OfficeUiCommand::SetMetafileBackdrop(bg_mode)),
            ));
        }
        return floating_pod_shell(theme).child(well).into_element();
    }

    match mode {
        OfficeInteractionMode::Read => render_read_mode_pod(
            snap,
            doc,
            theme,
            ai_popover_open,
            note_popover_open,
            dock_popover,
            bridge,
        ),
        OfficeInteractionMode::Review => render_review_mode_pod(
            snap,
            theme,
            ai_popover_open,
            note_popover_open,
            dock_popover,
            bridge,
        ),
        OfficeInteractionMode::Edit => render_edit_mode_pod(
            snap,
            doc,
            theme,
            dock_popover,
            ai_popover_open,
            note_popover_open,
            bridge,
        ),
    }
}

fn render_read_mode_pod(
    snap: &OfficeUiSnapshot,
    doc: &OfficeDocumentSnapshot,
    theme: OfficeTheme,
    ai_popover_open: Signal<bool>,
    note_popover_open: Signal<bool>,
    dock_popover: Signal<OfficeDockPopover>,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;
    let mut pod = floating_pod_shell(theme);

    match doc.engine {
        OfficeEngineFamily::Pptx => {
            let slide_total = match &doc.summary {
                OfficeFormatSummary::Pptx(p) => p.slide_count.max(1),
                _ => snap.rendered_pages.len().max(1),
            };
            let cur = snap.active_page_or_slide;
            let b_prev = Arc::clone(&bridge);
            let b_next = Arc::clone(&bridge);
            let nav_well = sub_well(theme)
                .child(pod_icon_btn(
                    icons::chevron_left(),
                    false,
                    cur == 0,
                    theme,
                    move || b_prev.send(OfficeUiCommand::SelectPageOrSlide(cur.saturating_sub(1))),
                ))
                .child(
                    view().px(px(6.0)).child(
                        text(format!(
                            "{:02} / {:02}",
                            (cur + 1).min(slide_total),
                            slide_total
                        ))
                        .text_size(px(11.5))
                        .tabular_nums()
                        .font_family(SharedString::from("monospace"))
                        .text_color(base.fg),
                    ),
                )
                .child(pod_icon_btn(
                    icons::chevron_right(),
                    false,
                    cur + 1 >= slide_total,
                    theme,
                    move || b_next.send(OfficeUiCommand::SelectPageOrSlide(cur + 1)),
                ));

            let b_notes = Arc::clone(&bridge);
            let b_wall = Arc::clone(&bridge);
            let in_wall = snap.pptx_layout == OfficePptxViewLayout::SlideWall;
            let view_well = sub_well(theme)
                .child(pod_text_btn(
                    locale.tr("Notes", "备注", "備忘稿"),
                    Some(icons::message_square()),
                    snap.speaker_notes_open,
                    false,
                    theme,
                    move || b_notes.send(OfficeUiCommand::ToggleSpeakerNotes),
                ))
                .child(pod_text_btn(
                    locale.tr("Slide wall", "分镜墙", "分鏡牆"),
                    Some(icons::calendar_grid()),
                    in_wall,
                    false,
                    theme,
                    move || {
                        b_wall.send(OfficeUiCommand::SetPptxLayout(if in_wall {
                            OfficePptxViewLayout::SingleSlide
                        } else {
                            OfficePptxViewLayout::SlideWall
                        }));
                    },
                ));

            pod = pod.child(nav_well).child(view_well);
        }
        OfficeEngineFamily::Docx => {
            let b_flow = Arc::clone(&bridge);
            let b_paper = Arc::clone(&bridge);
            let is_flow = snap.docx_layout == OfficeDocxViewLayout::AdaptiveFlow;
            let layout_well = sub_well(theme)
                .child(pod_text_btn(
                    locale.tr("Reading flow", "阅读流", "閱讀流"),
                    Some(icons::book_open()),
                    is_flow,
                    false,
                    theme,
                    move || {
                        b_flow.send(OfficeUiCommand::SetDocxLayout(
                            OfficeDocxViewLayout::AdaptiveFlow,
                        ));
                    },
                ))
                .child(pod_text_btn(
                    locale.tr("A4 pages", "A4 纸张", "A4 紙張"),
                    Some(icons::file_text()),
                    !is_flow,
                    false,
                    theme,
                    move || {
                        b_paper.send(OfficeUiCommand::SetDocxLayout(
                            OfficeDocxViewLayout::PrintPages,
                        ));
                    },
                ));

            let b_find = Arc::clone(&bridge);
            let next_find = !snap.find_open;
            let mut tools_well = sub_well(theme).child(pod_text_btn(
                locale.tr("Find", "查找", "尋找"),
                Some(icons::search()),
                snap.find_open,
                false,
                theme,
                move || b_find.send(OfficeUiCommand::SetFindOpen(next_find)),
            ));
            if let OfficeFormatSummary::Docx(d) = &doc.summary
                && d.content_controls > 0
            {
                let b_form = Arc::clone(&bridge);
                tools_well = tools_well.child(pod_text_btn(
                    locale.tr("Fields", "表单域", "表單欄位"),
                    Some(icons::check_circle()),
                    snap.form_fill_highlight,
                    false,
                    theme,
                    move || b_form.send(OfficeUiCommand::ToggleFormFillHighlight),
                ));
            }
            pod = pod.child(layout_well).child(tools_well);
        }
        _ => {
            let b_find = Arc::clone(&bridge);
            let next_find = !snap.find_open;
            let mut tools_well = sub_well(theme).child(pod_text_btn(
                locale.tr("Find", "查找单元格", "尋找儲存格"),
                Some(icons::search()),
                snap.find_open,
                false,
                theme,
                move || b_find.send(OfficeUiCommand::SetFindOpen(next_find)),
            ));
            if let Some(sel) = snap.selection.as_ref() {
                let anchor = sel.anchor.clone();
                let b_quote = Arc::clone(&bridge);
                tools_well = tools_well.child(pod_text_btn(
                    locale.tr("Quote range", "引用选区", "引用選取區"),
                    Some(icons::message_circle()),
                    false,
                    false,
                    theme,
                    move || {
                        b_quote.send(OfficeUiCommand::QuoteSelectionToChat {
                            anchor: anchor.clone(),
                        })
                    },
                ));
            }
            pod = pod.child(tools_well);
        }
    }

    pod.child(render_ai_pod_trigger(
        locale.tr("AI assistant", "AI 助手", "AI 助手"),
        ai_popover_open,
        note_popover_open,
        dock_popover,
        theme,
    ))
    .into_element()
}

fn render_review_mode_pod(
    snap: &OfficeUiSnapshot,
    theme: OfficeTheme,
    ai_popover_open: Signal<bool>,
    note_popover_open: Signal<bool>,
    dock_popover: Signal<OfficeDockPopover>,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let total = snap.total_review_item_count();
    let pending = snap.pending_proposal_count();
    let notes = snap.review_notes.len();

    let mut filter_well = sub_well(theme);
    for (flt, label) in [
        (
            OfficeReviewFilter::All,
            format!("{} ({total})", locale.tr("All", "全部", "全部")),
        ),
        (
            OfficeReviewFilter::Proposals,
            format!(
                "{} ({pending})",
                locale.tr("Proposals", "待审提案", "待審提案")
            ),
        ),
        (
            OfficeReviewFilter::Notes,
            format!("{} ({notes})", locale.tr("Notes", "批注", "註解")),
        ),
    ] {
        let b_flt = Arc::clone(&bridge);
        let drawer_closed = !snap.review_drawer_open;
        filter_well = filter_well.child(pod_text_btn(
            label,
            None,
            snap.review_filter == flt,
            false,
            theme,
            move || {
                b_flt.send(OfficeUiCommand::SetReviewFilter(flt));
                if drawer_closed {
                    b_flt.send(OfficeUiCommand::ToggleReviewDrawer);
                }
            },
        ));
    }

    let b_drawer = Arc::clone(&bridge);
    let actions_well = sub_well(theme)
        .child(pod_text_btn(
            locale.tr("Pin note", "添加批注", "新增註解"),
            Some(icons::plus()),
            note_popover_open.get(),
            false,
            theme,
            move || {
                dock_popover.set(OfficeDockPopover::None);
                ai_popover_open.set(false);
                note_popover_open.set(!note_popover_open.get_untracked());
            },
        ))
        .child(pod_icon_btn(
            icons::panel_right(),
            snap.review_drawer_open,
            false,
            theme,
            move || b_drawer.send(OfficeUiCommand::ToggleReviewDrawer),
        ));

    let trailing: AnyElement = if notes > 0 {
        let b_send = bridge;
        let label = locale.tr_fmt(
            "Send notes ({n})",
            "派发批注至会话 ({n})",
            "派發註解至對話 ({n})",
            &[("n", notes.to_string())],
        );
        button()
            .on_press(move || {
                b_send.send(OfficeUiCommand::DispatchReviewNotesToChat {
                    summary_instruction: None,
                });
            })
            .h(px(28.0))
            .px(px(11.0))
            .rounded(px(9.0))
            .bg(theme.ai_pill_bg)
            .border_1()
            .border_color(theme.ai_pill_border)
            .hover(move |s| s.bg(theme.selection_wash))
            .flex_row()
            .items_center()
            .gap(px(5.0))
            .child(
                svg(icons::sparkles())
                    .size(px(12.5))
                    .flex_shrink_0()
                    .text_color(theme.base.primary),
            )
            .child(
                text(label)
                    .text_size(px(11.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .tabular_nums()
                    .text_color(theme.base.primary),
            )
            .into_element()
    } else {
        render_ai_pod_trigger(
            locale.tr("AI review", "AI 审阅", "AI 審閱"),
            ai_popover_open,
            note_popover_open,
            dock_popover,
            theme,
        )
    };

    floating_pod_shell(theme)
        .child(filter_well)
        .child(actions_well)
        .child(trailing)
        .into_element()
}

fn render_edit_mode_pod(
    snap: &OfficeUiSnapshot,
    doc: &OfficeDocumentSnapshot,
    theme: OfficeTheme,
    dock_popover: Signal<OfficeDockPopover>,
    ai_popover_open: Signal<bool>,
    note_popover_open: Signal<bool>,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let b_undo = Arc::clone(&bridge);
    let b_redo = Arc::clone(&bridge);

    let history_well = sub_well(theme)
        .child(pod_icon_btn_with_tip(
            icons::rotate_ccw(),
            locale.tr(
                "Undo (Cmd/Ctrl+Z)",
                "撤销 (Cmd/Ctrl+Z)",
                "復原 (Cmd/Ctrl+Z)",
            ),
            false,
            !doc.can_undo || snap.busy,
            theme,
            move || b_undo.send(OfficeUiCommand::Undo),
        ))
        .child(pod_icon_btn_with_tip(
            icons::rotate_cw(),
            locale.tr(
                "Redo (Cmd/Ctrl+Shift+Z / Ctrl+Y)",
                "恢复 (Cmd/Ctrl+Shift+Z / Ctrl+Y)",
                "重做 (Cmd/Ctrl+Shift+Z / Ctrl+Y)",
            ),
            false,
            !doc.can_redo || snap.busy,
            theme,
            move || b_redo.send(OfficeUiCommand::Redo),
        ));

    let mut pod = floating_pod_shell(theme).child(history_well);

    match doc.engine {
        OfficeEngineFamily::Pptx => {
            let slide_idx = snap.active_page_or_slide;
            let slide_total = match &doc.summary {
                OfficeFormatSummary::Pptx(p) => p.slide_count,
                _ => snap.rendered_pages.len(),
            };
            let b_add_slide = Arc::clone(&bridge);
            let b_tb = Arc::clone(&bridge);
            let b_dup = Arc::clone(&bridge);

            let mut author_well = sub_well(theme)
                .child(pod_text_btn(
                    locale.tr("New slide", "新幻灯片", "新投影片"),
                    Some(icons::plus()),
                    false,
                    snap.busy,
                    theme,
                    move || {
                        b_add_slide.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::PptxInsertSlide {
                                index: slide_idx + 1,
                            },
                        ]));
                    },
                ))
                .child(pod_text_btn(
                    locale.tr("Text box", "文本框", "文字方塊"),
                    Some(icons::pencil()),
                    false,
                    snap.busy,
                    theme,
                    move || {
                        b_tb.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::PptxAddTextBox {
                                slide_index: slide_idx,
                                text: "输入标题或要点".to_owned(),
                            },
                        ]));
                    },
                ))
                .child(pod_text_btn(
                    locale.tr("Shapes", "插入形状", "插入圖案"),
                    Some(icons::layers()),
                    dock_popover.get() == OfficeDockPopover::PptxInsertShape,
                    snap.busy,
                    theme,
                    move || {
                        toggle_dock_popover(
                            dock_popover,
                            OfficeDockPopover::PptxInsertShape,
                            ai_popover_open,
                            note_popover_open,
                        )
                    },
                ))
                .child(pod_icon_btn(
                    icons::copy(),
                    false,
                    snap.busy,
                    theme,
                    move || {
                        b_dup.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::PptxDuplicateSlide {
                                slide_index: slide_idx,
                            },
                        ]));
                    },
                ));

            if slide_total > 1 {
                if slide_idx > 0 {
                    let b_up = Arc::clone(&bridge);
                    author_well = author_well.child(pod_icon_btn_with_tip(
                        icons::chevron_up(),
                        locale.tr("Move slide up", "上移幻灯片", "上移投影片"),
                        false,
                        snap.busy,
                        theme,
                        move || {
                            b_up.send(OfficeUiCommand::ApplyEdits(vec![
                                OfficeEditOperation::PptxMoveSlide {
                                    from_index: slide_idx,
                                    to_index: slide_idx - 1,
                                },
                            ]));
                        },
                    ));
                }
                if slide_idx + 1 < slide_total {
                    let b_down = Arc::clone(&bridge);
                    author_well = author_well.child(pod_icon_btn_with_tip(
                        icons::chevron_down(),
                        locale.tr("Move slide down", "下移幻灯片", "下移投影片"),
                        false,
                        snap.busy,
                        theme,
                        move || {
                            b_down.send(OfficeUiCommand::ApplyEdits(vec![
                                OfficeEditOperation::PptxMoveSlide {
                                    from_index: slide_idx,
                                    to_index: slide_idx + 1,
                                },
                            ]));
                        },
                    ));
                }
                let b_del = Arc::clone(&bridge);
                author_well = author_well.child(pod_icon_btn(
                    icons::trash(),
                    false,
                    snap.busy,
                    theme,
                    move || {
                        b_del.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::PptxDeleteSlide {
                                slide_index: slide_idx,
                            },
                        ]));
                    },
                ));
            }

            let b_notes = Arc::clone(&bridge);
            let b_wall = Arc::clone(&bridge);
            let in_wall = snap.pptx_layout == OfficePptxViewLayout::SlideWall;
            let view_well = sub_well(theme)
                .child(pod_icon_btn(
                    icons::message_square(),
                    snap.speaker_notes_open,
                    false,
                    theme,
                    move || b_notes.send(OfficeUiCommand::ToggleSpeakerNotes),
                ))
                .child(pod_icon_btn(
                    icons::calendar_grid(),
                    in_wall,
                    false,
                    theme,
                    move || {
                        b_wall.send(OfficeUiCommand::SetPptxLayout(if in_wall {
                            OfficePptxViewLayout::SingleSlide
                        } else {
                            OfficePptxViewLayout::SlideWall
                        }));
                    },
                ));

            pod = pod
                .child(author_well)
                .child(view_well)
                .child(render_ai_pod_trigger(
                    locale.tr("AI rewrite", "AI 改写", "AI 改寫"),
                    ai_popover_open,
                    note_popover_open,
                    dock_popover,
                    theme,
                ));
        }
        OfficeEngineFamily::Docx => {
            let active_para = active_docx_paragraph_state(snap);
            let para_anchor = active_para
                .as_ref()
                .map(|p| p.anchor.clone())
                .unwrap_or_else(|| "p0".to_owned());
            let cur_bold = active_para.as_ref().is_some_and(|p| p.bold);
            let cur_italic = active_para.as_ref().is_some_and(|p| p.italic);
            let cur_underline = active_para.as_ref().is_some_and(|p| p.underline);
            let cur_strike = active_para.as_ref().is_some_and(|p| p.strike);
            let style_badge = active_para
                .as_ref()
                .and_then(|p| p.heading_level)
                .map(|lvl| format!("H{lvl}"))
                .unwrap_or_else(|| locale.tr("Body", "正文", "內文").to_owned());

            let style_well = sub_well(theme).child(pod_text_btn(
                format!("{style_badge} ▾"),
                None,
                dock_popover.get() == OfficeDockPopover::DocxParagraphStyle,
                snap.busy,
                theme,
                move || {
                    toggle_dock_popover(
                        dock_popover,
                        OfficeDockPopover::DocxParagraphStyle,
                        ai_popover_open,
                        note_popover_open,
                    );
                },
            ));

            let b_bold = Arc::clone(&bridge);
            let a_bold = para_anchor.clone();
            let b_italic = Arc::clone(&bridge);
            let a_italic = para_anchor.clone();
            let b_under = Arc::clone(&bridge);
            let a_under = para_anchor.clone();
            let b_strike = Arc::clone(&bridge);
            let a_strike = para_anchor.clone();

            let typo_well = sub_well(theme)
                .child(pod_monogram_btn(
                    "B",
                    true,
                    false,
                    false,
                    cur_bold,
                    snap.busy,
                    theme,
                    move || {
                        b_bold.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::DocxFormatParagraph {
                                anchor: a_bold.clone(),
                                bold: Some(!cur_bold),
                                italic: None,
                                underline: None,
                                strike: None,
                                alignment: None,
                            },
                        ]));
                    },
                ))
                .child(pod_monogram_btn(
                    "I",
                    false,
                    true,
                    false,
                    cur_italic,
                    snap.busy,
                    theme,
                    move || {
                        b_italic.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::DocxFormatParagraph {
                                anchor: a_italic.clone(),
                                bold: None,
                                italic: Some(!cur_italic),
                                underline: None,
                                strike: None,
                                alignment: None,
                            },
                        ]));
                    },
                ))
                .child(pod_monogram_btn(
                    "U",
                    false,
                    false,
                    true,
                    cur_underline,
                    snap.busy,
                    theme,
                    move || {
                        b_under.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::DocxFormatParagraph {
                                anchor: a_under.clone(),
                                bold: None,
                                italic: None,
                                underline: Some(!cur_underline),
                                strike: None,
                                alignment: None,
                            },
                        ]));
                    },
                ))
                .child(pod_monogram_btn(
                    "S",
                    false,
                    false,
                    false,
                    cur_strike,
                    snap.busy,
                    theme,
                    move || {
                        b_strike.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::DocxFormatParagraph {
                                anchor: a_strike.clone(),
                                bold: None,
                                italic: None,
                                underline: None,
                                strike: Some(!cur_strike),
                                alignment: None,
                            },
                        ]));
                    },
                ));

            let b_ins = Arc::clone(&bridge);
            let a_ins = para_anchor.clone();
            let b_bull = Arc::clone(&bridge);
            let a_bull = para_anchor.clone();
            let b_num = Arc::clone(&bridge);
            let a_num = para_anchor.clone();
            let b_tbl = Arc::clone(&bridge);
            let a_tbl = para_anchor.clone();
            let b_del_p = Arc::clone(&bridge);
            let a_del_p = para_anchor;
            let struct_well = sub_well(theme)
                .child(pod_text_btn(
                    locale.tr("• List", "• 列表", "• 清單"),
                    None,
                    false,
                    snap.busy,
                    theme,
                    move || {
                        b_bull.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::DocxToggleList {
                                anchor: a_bull.clone(),
                                ordered: false,
                            },
                        ]));
                    },
                ))
                .child(pod_text_btn(
                    locale.tr("1. List", "1. 编号", "1. 編號"),
                    None,
                    false,
                    snap.busy,
                    theme,
                    move || {
                        b_num.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::DocxToggleList {
                                anchor: a_num.clone(),
                                ordered: true,
                            },
                        ]));
                    },
                ))
                .child(pod_text_btn(
                    locale.tr("Paragraph", "插段落", "插段落"),
                    Some(icons::plus()),
                    false,
                    snap.busy,
                    theme,
                    move || {
                        b_ins.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::DocxInsertParagraph {
                                after_anchor: a_ins.clone(),
                                text: "新段落内容".to_owned(),
                                style_id: None,
                            },
                        ]));
                    },
                ))
                .child(pod_text_btn(
                    locale.tr("Table", "插表格", "插表格"),
                    Some(icons::calendar_grid()),
                    false,
                    snap.busy,
                    theme,
                    move || {
                        b_tbl.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::DocxInsertTable {
                                after_anchor: a_tbl.clone(),
                                rows: 3,
                                cols: 3,
                            },
                        ]));
                    },
                ))
                .child(pod_icon_btn(
                    icons::trash(),
                    false,
                    snap.busy,
                    theme,
                    move || {
                        b_del_p.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::DocxDeleteParagraph {
                                anchor: a_del_p.clone(),
                            },
                        ]));
                    },
                ));

            pod = pod
                .child(style_well)
                .child(typo_well)
                .child(struct_well)
                .child(render_ai_pod_trigger(
                    locale.tr("AI polish", "AI 润色", "AI 潤飾"),
                    ai_popover_open,
                    note_popover_open,
                    dock_popover,
                    theme,
                ));
        }
        _ => {
            // XLSX authoring pod
            let sheet_idx = snap.active_sheet_index;
            let range_a1 = active_xlsx_range_a1(snap);
            let cell_state = active_xlsx_cell_state(snap);
            let cur_bold = cell_state.map(|c| c.bold).unwrap_or(false);
            let cur_italic = cell_state.map(|c| c.italic).unwrap_or(false);
            let cur_wrap = cell_state.map(|c| c.wrap_text).unwrap_or(false);
            let cur_border = cell_state.map(|c| c.has_border).unwrap_or(false);

            let b_bold = Arc::clone(&bridge);
            let r_bold = range_a1.clone();
            let b_italic = Arc::clone(&bridge);
            let r_italic = range_a1.clone();
            let b_border = Arc::clone(&bridge);
            let r_border = range_a1.clone();
            let b_wrap = Arc::clone(&bridge);
            let r_wrap = range_a1.clone();

            let mut style_well = sub_well(theme)
                .child(pod_monogram_btn(
                    "B",
                    true,
                    false,
                    false,
                    cur_bold,
                    snap.busy,
                    theme,
                    move || {
                        b_bold.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::XlsxPatchRangeStyle {
                                sheet_index: sheet_idx,
                                range_a1: r_bold.clone(),
                                bold: Some(!cur_bold),
                                italic: None,
                                text_color: None,
                                fill_color: None,
                                border_preset: None,
                                horizontal_align: None,
                                wrap_text: None,
                            },
                        ]));
                    },
                ))
                .child(pod_monogram_btn(
                    "I",
                    false,
                    true,
                    false,
                    cur_italic,
                    snap.busy,
                    theme,
                    move || {
                        b_italic.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::XlsxPatchRangeStyle {
                                sheet_index: sheet_idx,
                                range_a1: r_italic.clone(),
                                bold: None,
                                italic: Some(!cur_italic),
                                text_color: None,
                                fill_color: None,
                                border_preset: None,
                                horizontal_align: None,
                                wrap_text: None,
                            },
                        ]));
                    },
                ))
                .child(pod_text_btn(
                    locale.tr("Fill ▾", "底色 ▾", "底色 ▾"),
                    Some(icons::palette()),
                    dock_popover.get() == OfficeDockPopover::XlsxFillColor,
                    snap.busy,
                    theme,
                    move || {
                        toggle_dock_popover(
                            dock_popover,
                            OfficeDockPopover::XlsxFillColor,
                            ai_popover_open,
                            note_popover_open,
                        );
                    },
                ))
                .child(pod_text_btn(
                    locale.tr("Conditional ▾", "条件格式 ▾", "條件格式 ▾"),
                    Some(icons::palette()),
                    dock_popover.get() == OfficeDockPopover::XlsxConditionalFormatting,
                    snap.busy,
                    theme,
                    move || {
                        toggle_dock_popover(
                            dock_popover,
                            OfficeDockPopover::XlsxConditionalFormatting,
                            ai_popover_open,
                            note_popover_open,
                        );
                    },
                ))
                .child(pod_text_btn(
                    locale.tr("Border", "边框", "框線"),
                    None,
                    cur_border,
                    snap.busy,
                    theme,
                    move || {
                        let preset = if cur_border { "none" } else { "all" };
                        b_border.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::XlsxPatchRangeStyle {
                                sheet_index: sheet_idx,
                                range_a1: r_border.clone(),
                                bold: None,
                                italic: None,
                                text_color: None,
                                fill_color: None,
                                border_preset: Some(preset.to_owned()),
                                horizontal_align: None,
                                wrap_text: None,
                            },
                        ]));
                    },
                ))
                .child(pod_text_btn(
                    locale.tr("Wrap", "换行", "換行"),
                    None,
                    cur_wrap,
                    snap.busy,
                    theme,
                    move || {
                        b_wrap.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::XlsxPatchRangeStyle {
                                sheet_index: sheet_idx,
                                range_a1: r_wrap.clone(),
                                bold: None,
                                italic: None,
                                text_color: None,
                                fill_color: None,
                                border_preset: None,
                                horizontal_align: None,
                                wrap_text: Some(!cur_wrap),
                            },
                        ]));
                    },
                ));

            let cur_align = cell_state.and_then(|c| c.horizontal_align.as_deref());
            for (align_key, align_lbl) in [
                ("left", locale.tr("L", "左", "左")),
                ("center", locale.tr("C", "中", "中")),
                ("right", locale.tr("R", "右", "右")),
            ] {
                let b_al = Arc::clone(&bridge);
                let r_al = range_a1.clone();
                let ak = align_key.to_owned();
                let is_active = cur_align == Some(align_key);
                style_well = style_well.child(pod_text_btn(
                    align_lbl,
                    None,
                    is_active,
                    snap.busy,
                    theme,
                    move || {
                        b_al.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::XlsxPatchRangeStyle {
                                sheet_index: sheet_idx,
                                range_a1: r_al.clone(),
                                bold: None,
                                italic: None,
                                text_color: None,
                                fill_color: None,
                                border_preset: None,
                                horizontal_align: Some(ak.clone()),
                                wrap_text: None,
                            },
                        ]));
                    },
                ));
            }

            let b_autosum = Arc::clone(&bridge);
            let sum_plan = {
                let sel_anchor = snap.selection.as_ref().map(|s| s.anchor.as_str());
                let vp_opt = snap.xlsx_viewport.as_ref();
                crate::xlsx_grid::plan_xlsx_autosum(sel_anchor, |r, c| {
                    vp_opt.is_some_and(|vp| {
                        vp.cells.iter().any(|cell| {
                            cell.row == r
                                && cell.col == c
                                && cell.value_kind == vibex_core::OfficeCellValueKind::Number
                        })
                    })
                })
            };
            let sheet_name_for_sum = snap
                .xlsx_viewport
                .as_ref()
                .map(|v| v.sheet_name.clone())
                .unwrap_or_else(|| "Sheet1".to_owned());

            let mut num_well = sub_well(theme)
                .child(pod_text_btn(
                    locale.tr("Format ▾", "数值格式 ▾", "數值格式 ▾"),
                    None,
                    dock_popover.get() == OfficeDockPopover::XlsxNumberFormat,
                    snap.busy,
                    theme,
                    move || {
                        toggle_dock_popover(
                            dock_popover,
                            OfficeDockPopover::XlsxNumberFormat,
                            ai_popover_open,
                            note_popover_open,
                        );
                    },
                ))
                .child(pod_text_btn(
                    locale.tr("Σ Sum", "Σ 求和", "Σ 加總"),
                    None,
                    false,
                    snap.busy || sum_plan.is_none(),
                    theme,
                    move || {
                        if let Some((dest_a1, formula)) = sum_plan.clone() {
                            b_autosum.send(OfficeUiCommand::SelectAnchor {
                                anchor: format!("{sheet_name_for_sum}!{dest_a1}"),
                                label: dest_a1.clone(),
                                formula_or_raw: Some(formula.clone()),
                                editable: true,
                            });
                            b_autosum.send(OfficeUiCommand::ApplyEdits(vec![
                                OfficeEditOperation::XlsxSetCellInput {
                                    sheet_index: sheet_idx,
                                    cell_a1: dest_a1,
                                    input: formula,
                                },
                            ]));
                        }
                    },
                ));

            let is_merged = cell_state.is_some_and(|c| c.merge_span.is_some());
            if is_merged {
                let b_unmerge = Arc::clone(&bridge);
                let r_unmerge = range_a1.clone();
                num_well = num_well.child(pod_text_btn(
                    locale.tr("Unmerge", "取消合并", "取消合併"),
                    None,
                    true,
                    snap.busy,
                    theme,
                    move || {
                        b_unmerge.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::XlsxUnmergeCells {
                                sheet_index: sheet_idx,
                                range_a1: r_unmerge.clone(),
                            },
                        ]));
                    },
                ));
            } else if range_a1.contains(':') {
                let b_merge = Arc::clone(&bridge);
                let r_merge = range_a1.clone();
                num_well = num_well.child(pod_text_btn(
                    locale.tr("Merge", "合并", "合併"),
                    None,
                    false,
                    snap.busy,
                    theme,
                    move || {
                        b_merge.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::XlsxMergeCells {
                                sheet_index: sheet_idx,
                                range_a1: r_merge.clone(),
                            },
                        ]));
                    },
                ));
            }

            let frozen_rows = snap
                .xlsx_viewport
                .as_ref()
                .map(|v| v.frozen_rows)
                .unwrap_or(0);
            let frozen_cols = snap
                .xlsx_viewport
                .as_ref()
                .map(|v| v.frozen_cols)
                .unwrap_or(0);
            let freeze_active = frozen_rows > 0
                || frozen_cols > 0
                || dock_popover.get() == OfficeDockPopover::XlsxFreezePanes;
            let freeze_label = match (frozen_rows, frozen_cols) {
                (0, 0) => locale.tr("Freeze ▾", "冻结窗格 ▾", "凍結窗格 ▾").to_owned(),
                (1, 0) => locale
                    .tr("Frozen row 1 ▾", "已冻结首行 ▾", "已凍結首列 ▾")
                    .to_owned(),
                (0, 1) => locale
                    .tr("Frozen col A ▾", "已冻结首列 ▾", "已凍結首欄 ▾")
                    .to_owned(),
                (r, 0) => locale.tr_fmt(
                    "Frozen {r} rows ▾",
                    "已冻结前 {r} 行 ▾",
                    "已凍結前 {r} 列 ▾",
                    &[("r", r.to_string())],
                ),
                (0, c) => locale.tr_fmt(
                    "Frozen {c} cols ▾",
                    "已冻结前 {c} 列 ▾",
                    "已凍結前 {c} 欄 ▾",
                    &[("c", c.to_string())],
                ),
                (r, c) => locale.tr_fmt(
                    "Frozen {r}R·{c}C ▾",
                    "已冻结 {r}行·{c}列 ▾",
                    "已凍結 {r}列·{c}欄 ▾",
                    &[("r", r.to_string()), ("c", c.to_string())],
                ),
            };

            let data_well = sub_well(theme)
                .child(pod_text_btn(
                    locale.tr("Rows & Sort ▾", "行列与排序 ▾", "行列與排序 ▾"),
                    Some(icons::arrow_up_down()),
                    dock_popover.get() == OfficeDockPopover::XlsxDataOps,
                    snap.busy,
                    theme,
                    move || {
                        toggle_dock_popover(
                            dock_popover,
                            OfficeDockPopover::XlsxDataOps,
                            ai_popover_open,
                            note_popover_open,
                        );
                    },
                ))
                .child(pod_text_btn(
                    locale.tr("Sheet ▾", "工作表 ▾", "工作表 ▾"),
                    Some(icons::copy()),
                    dock_popover.get() == OfficeDockPopover::XlsxSheetOps,
                    snap.busy,
                    theme,
                    move || {
                        toggle_dock_popover(
                            dock_popover,
                            OfficeDockPopover::XlsxSheetOps,
                            ai_popover_open,
                            note_popover_open,
                        );
                    },
                ))
                .child(pod_text_btn(
                    freeze_label,
                    None,
                    freeze_active,
                    snap.busy,
                    theme,
                    move || {
                        toggle_dock_popover(
                            dock_popover,
                            OfficeDockPopover::XlsxFreezePanes,
                            ai_popover_open,
                            note_popover_open,
                        );
                    },
                ));

            pod = pod
                .child(style_well)
                .child(num_well)
                .child(data_well)
                .child(render_ai_pod_trigger(
                    locale.tr("AI formula", "AI 公式", "AI 公式"),
                    ai_popover_open,
                    note_popover_open,
                    dock_popover,
                    theme,
                ));
        }
    }

    pod.into_element()
}

fn render_right_scale_capsule(
    snap: &OfficeUiSnapshot,
    doc: &OfficeDocumentSnapshot,
    theme: OfficeTheme,
    font_anchor: &ElementRef,
    font_popover_open: Signal<bool>,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;
    let mut capsule = floating_pod_shell(theme);

    if let Some(notice) = snap.status_notice.as_ref() {
        let b_dismiss = Arc::clone(&bridge);
        capsule = capsule.child(
            button()
                .on_press(move || b_dismiss.send(OfficeUiCommand::DismissNotice))
                .h(px(26.0))
                .px(px(8.0))
                .rounded(px(8.0))
                .bg(theme.sub_well_bg)
                .hover(move |s| s.bg(base.surface_hover))
                .max_w(px(196.0))
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .child(
                    text(notice.clone())
                        .text_size(px(11.0))
                        .text_color(base.fg_secondary)
                        .truncate(),
                )
                .child(
                    svg(icons::x_mark())
                        .size(px(10.0))
                        .flex_shrink_0()
                        .text_color(base.fg_muted),
                ),
        );
    }

    if !doc.font_substitutions.is_empty() && !snap.compact_mode {
        let count = doc.font_substitutions.len();
        let label = locale.tr_fmt(
            "Fonts ({n})",
            "字体映射 ({n})",
            "字型映射 ({n})",
            &[("n", count.to_string())],
        );
        capsule = capsule.child(view().element_ref(font_anchor).child(pod_text_btn(
            label,
            Some(icons::info()),
            font_popover_open.get(),
            false,
            theme,
            move || font_popover_open.set(!font_popover_open.get_untracked()),
        )));
    }

    let cur_zoom = snap.zoom_percent;
    let b_out = Arc::clone(&bridge);
    let b_reset = Arc::clone(&bridge);
    let b_in = bridge;

    let zoom_well = vibex_nsh_ui::zoom_stepper_well(
        cur_zoom,
        50,
        300,
        locale,
        theme.spatial,
        move || {
            b_out.send(OfficeUiCommand::SetZoomPercent(
                cur_zoom.saturating_sub(15).max(50),
            ))
        },
        move || b_reset.send(OfficeUiCommand::FitZoomWidth),
        move || b_in.send(OfficeUiCommand::SetZoomPercent((cur_zoom + 15).min(300))),
    );

    capsule.child(zoom_well).into_element()
}

/// Renders the active dock sub-popover floating directly above the center tool pod.
pub fn render_dock_popover_overlay(
    snap: &OfficeUiSnapshot,
    kind: OfficeDockPopover,
    dock_popover: Signal<OfficeDockPopover>,
    conditional_threshold_draft: Signal<String>,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;
    let sheet_idx = snap.active_sheet_index;
    let range_a1 = active_xlsx_range_a1(snap);

    let card: AnyElement = match kind {
        OfficeDockPopover::None => return view().into_element(),
        OfficeDockPopover::DocxParagraphStyle => {
            let anchor = active_docx_paragraph_state(snap)
                .map(|p| p.anchor)
                .unwrap_or_else(|| "p0".to_owned());
            let mut col = popover_card_shell(200.0, theme);
            for (style_id, label) in [
                ("Normal", locale.tr("Body text", "正文段落", "內文段落")),
                (
                    "Title",
                    locale.tr("Document title", "文档主标题", "文件主標題"),
                ),
                (
                    "Heading1",
                    locale.tr("Heading 1", "一级章节 (H1)", "一級章節 (H1)"),
                ),
                (
                    "Heading2",
                    locale.tr("Heading 2", "二级章节 (H2)", "二級章節 (H2)"),
                ),
                (
                    "Heading3",
                    locale.tr("Heading 3", "三级章节 (H3)", "三級章節 (H3)"),
                ),
                ("Quote", locale.tr("Callout quote", "引用块", "引言區塊")),
            ] {
                let b = Arc::clone(&bridge);
                let a = anchor.clone();
                let sid = style_id.to_owned();
                col = col.child(popover_item_btn(label, theme, move || {
                    dock_popover.set(OfficeDockPopover::None);
                    b.send(OfficeUiCommand::ApplyEdits(vec![
                        OfficeEditOperation::DocxSetParagraphStyle {
                            anchor: a.clone(),
                            style_id: sid.clone(),
                        },
                    ]));
                }));
            }
            let b_pb = Arc::clone(&bridge);
            let a_pb = anchor;
            col = col.child(popover_item_btn(
                locale.tr(
                    "Insert page break",
                    "在此后插入分页符",
                    "在此後插入分頁符號",
                ),
                theme,
                move || {
                    dock_popover.set(OfficeDockPopover::None);
                    b_pb.send(OfficeUiCommand::ApplyEdits(vec![
                        OfficeEditOperation::DocxInsertPageBreak {
                            after_anchor: a_pb.clone(),
                        },
                    ]));
                },
            ));
            col.into_element()
        }
        OfficeDockPopover::XlsxFillColor => {
            let mut row = view()
                .p(px(8.0))
                .rounded(px(12.0))
                .bg(theme.island_bg)
                .border_1()
                .border_color(theme.island_rim)
                .shadow_lg()
                .flex_row()
                .items_center()
                .gap(px(6.0));

            for (hex_opt, swatch_rgb, label) in [
                (None, 0x000000u32, locale.tr("Clear", "无底色", "無底色")),
                (Some("#FEF3C7"), 0xFEF3C7, "Amber"),
                (Some("#DBEAFE"), 0xDBEAFE, "Blue"),
                (Some("#DCFCE7"), 0xDCFCE7, "Green"),
                (Some("#FFE4E6"), 0xFFE4E6, "Rose"),
                (Some("#F3E8FF"), 0xF3E8FF, "Violet"),
                (Some("#E2E8F0"), 0xE2E8F0, "Slate"),
            ] {
                let b = Arc::clone(&bridge);
                let r = range_a1.clone();
                let clear = hex_opt.is_none();
                let fill = Some(hex_opt.unwrap_or("none").to_owned());
                let swatch: AnyElement = if clear {
                    text(label)
                        .text_size(px(11.0))
                        .text_color(base.fg_secondary)
                        .into_element()
                } else {
                    view()
                        .size(px(18.0))
                        .rounded(px(5.0))
                        .bg(rgb(swatch_rgb))
                        .border_1()
                        .border_color(theme.paper_border)
                        .into_element()
                };
                row = row.child(
                    button()
                        .on_press(move || {
                            dock_popover.set(OfficeDockPopover::None);
                            b.send(OfficeUiCommand::ApplyEdits(vec![
                                OfficeEditOperation::XlsxPatchRangeStyle {
                                    sheet_index: sheet_idx,
                                    range_a1: r.clone(),
                                    bold: None,
                                    italic: None,
                                    text_color: None,
                                    fill_color: fill.clone(),
                                    border_preset: None,
                                    horizontal_align: None,
                                    wrap_text: None,
                                },
                            ]));
                        })
                        .h(px(26.0))
                        .px(px(if clear { 8.0 } else { 4.0 }))
                        .rounded(px(7.0))
                        .hover(move |s| s.bg(base.surface_hover))
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .child(swatch),
                );
            }
            row.into_element()
        }
        OfficeDockPopover::XlsxNumberFormat => {
            let mut col = popover_card_shell(210.0, theme);
            for (pattern, label) in [
                ("General", locale.tr("General", "常规", "通用")),
                (
                    "#,##0.00",
                    locale.tr("Decimal (1,234.56)", "千分位小数 (1,234.56)", "千分位小數"),
                ),
                (
                    "#,##0",
                    locale.tr("Integer (1,234)", "整数千分位 (1,234)", "整數千分位"),
                ),
                (
                    "¥#,##0.00",
                    locale.tr("Currency (¥)", "人民币货币 (¥)", "人民幣貨幣"),
                ),
                (
                    "$#,##0.00",
                    locale.tr("Currency ($)", "美元货币 ($)", "美元貨幣"),
                ),
                (
                    "0.00%",
                    locale.tr("Percentage (%)", "百分比 (0.00%)", "百分比"),
                ),
                (
                    "yyyy-mm-dd",
                    locale.tr("ISO Date", "日期 (yyyy-mm-dd)", "日期"),
                ),
            ] {
                let b = Arc::clone(&bridge);
                let r = range_a1.clone();
                let pat = pattern.to_owned();
                col = col.child(popover_item_btn(label, theme, move || {
                    dock_popover.set(OfficeDockPopover::None);
                    b.send(OfficeUiCommand::ApplyEdits(vec![
                        OfficeEditOperation::XlsxSetRangeNumberFormat {
                            sheet_index: sheet_idx,
                            range_a1: r.clone(),
                            format_pattern: pat.clone(),
                        },
                    ]));
                }));
            }
            col.into_element()
        }
        OfficeDockPopover::XlsxDataOps => {
            let sort_range = if range_a1.contains(':') {
                range_a1.clone()
            } else if let Some(vp) = snap.xlsx_viewport.as_ref() {
                let last_col =
                    crate::xlsx_grid::col_index_to_letters(vp.total_cols.saturating_sub(1));
                let last_row = vp.total_rows.max(2);
                format!("A2:{last_col}{last_row}")
            } else {
                range_a1.clone()
            };

            let b_asc = Arc::clone(&bridge);
            let r_asc = sort_range.clone();
            let b_desc = Arc::clone(&bridge);
            let r_desc = sort_range.clone();
            let b_filter = Arc::clone(&bridge);
            let r_filter = sort_range;
            let next_filter = !snap.auto_filter_enabled;
            let b_row = Arc::clone(&bridge);
            let r_row = range_a1.clone();
            let b_row_after = Arc::clone(&bridge);
            let r_row_after = range_a1.clone();
            let b_del_row = Arc::clone(&bridge);
            let r_del_row = range_a1.clone();
            let b_col = Arc::clone(&bridge);
            let r_col = range_a1.clone();
            let b_del_col = Arc::clone(&bridge);
            let r_del_col = range_a1.clone();
            let b_autofit = Arc::clone(&bridge);
            let r_autofit = range_a1.clone();
            let b_clr = bridge;
            let r_clr = range_a1;

            popover_card_shell(224.0, theme)
                .child(popover_item_btn(
                    locale.tr(
                        "Clear selected cells (Del)",
                        "清空所选单元格 (Del)",
                        "清空所選儲存格 (Del)",
                    ),
                    theme,
                    move || {
                        dock_popover.set(OfficeDockPopover::None);
                        b_clr.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::XlsxClearRange {
                                sheet_index: sheet_idx,
                                range_a1: r_clr.clone(),
                            },
                        ]));
                    },
                ))
                .child(popover_item_btn(
                    locale.tr("Sort ascending (A → Z)", "按首列升序排列", "按首欄遞增排序"),
                    theme,
                    move || {
                        dock_popover.set(OfficeDockPopover::None);
                        b_asc.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::XlsxSortRange {
                                sheet_index: sheet_idx,
                                range_a1: r_asc.clone(),
                                ascending: true,
                            },
                        ]));
                    },
                ))
                .child(popover_item_btn(
                    locale.tr(
                        "Sort descending (Z → A)",
                        "按首列降序排列",
                        "按首欄遞減排序",
                    ),
                    theme,
                    move || {
                        dock_popover.set(OfficeDockPopover::None);
                        b_desc.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::XlsxSortRange {
                                sheet_index: sheet_idx,
                                range_a1: r_desc.clone(),
                                ascending: false,
                            },
                        ]));
                    },
                ))
                .child(popover_item_btn(
                    locale.tr("Toggle auto-filter", "切换表头自动筛选", "切換表頭自動篩選"),
                    theme,
                    move || {
                        dock_popover.set(OfficeDockPopover::None);
                        b_filter.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::XlsxSetAutoFilter {
                                sheet_index: sheet_idx,
                                range_a1: r_filter.clone(),
                                enabled: next_filter,
                            },
                        ]));
                    },
                ))
                .child(popover_item_btn(
                    locale.tr("Insert row above", "在上方插入一行", "在上方插入一列"),
                    theme,
                    move || {
                        dock_popover.set(OfficeDockPopover::None);
                        b_row.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::XlsxInsertRows {
                                sheet_index: sheet_idx,
                                range_a1: r_row.clone(),
                                before: true,
                            },
                        ]));
                    },
                ))
                .child(popover_item_btn(
                    locale.tr("Insert row below", "在下方插入一行", "在下方插入一列"),
                    theme,
                    move || {
                        dock_popover.set(OfficeDockPopover::None);
                        b_row_after.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::XlsxInsertRows {
                                sheet_index: sheet_idx,
                                range_a1: r_row_after.clone(),
                                before: false,
                            },
                        ]));
                    },
                ))
                .child(popover_item_btn(
                    locale.tr("Delete selected rows", "删除所选整行", "刪除所選整列"),
                    theme,
                    move || {
                        dock_popover.set(OfficeDockPopover::None);
                        b_del_row.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::XlsxDeleteRows {
                                sheet_index: sheet_idx,
                                range_a1: r_del_row.clone(),
                            },
                        ]));
                    },
                ))
                .child(popover_item_btn(
                    locale.tr("Insert column left", "在左侧插入一列", "在左側插入一欄"),
                    theme,
                    move || {
                        dock_popover.set(OfficeDockPopover::None);
                        b_col.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::XlsxInsertColumns {
                                sheet_index: sheet_idx,
                                range_a1: r_col.clone(),
                                before: true,
                            },
                        ]));
                    },
                ))
                .child(popover_item_btn(
                    locale.tr("Delete selected columns", "删除所选整列", "刪除所選整欄"),
                    theme,
                    move || {
                        dock_popover.set(OfficeDockPopover::None);
                        b_del_col.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::XlsxDeleteColumns {
                                sheet_index: sheet_idx,
                                range_a1: r_del_col.clone(),
                            },
                        ]));
                    },
                ))
                .child(popover_item_btn(
                    locale.tr(
                        "AutoFit selected column width",
                        "自动适配列宽 (AutoFit)",
                        "自動調整欄寬 (AutoFit)",
                    ),
                    theme,
                    move || {
                        dock_popover.set(OfficeDockPopover::None);
                        b_autofit.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::XlsxAutoFitColumns {
                                sheet_index: sheet_idx,
                                range_a1: r_autofit.clone(),
                            },
                        ]));
                    },
                ))
                .into_element()
        }
        OfficeDockPopover::XlsxConditionalFormatting => {
            let range = range_a1.clone();
            let sheet_index = sheet_idx;
            let threshold = conditional_threshold_draft;
            let submit_bridge = Arc::clone(&bridge);
            let submit_range = range.clone();
            let mut card = popover_card_shell(252.0, theme)
                .child(
                    view()
                        .w_full()
                        .px(px(6.0))
                        .pt(px(2.0))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            text(locale.tr(
                                "Apply to selection",
                                "应用到所选区域",
                                "套用至選取範圍",
                            ))
                            .text_size(px(11.0))
                            .text_color(base.fg_secondary),
                        )
                        .child(
                            text(range.clone())
                                .text_size(px(11.0))
                                .font_family(SharedString::from("monospace"))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(base.fg),
                        ),
                )
                .child(
                    view().w_full().px(px(6.0)).pb(px(4.0)).child(
                        view()
                            .w_full()
                            .h(px(26.0))
                            .px(px(8.0))
                            .rounded(px(6.0))
                            .bg(base.field_bg(false))
                            .border_1()
                            .border_color(base.input_border)
                            .flex_row()
                            .items_center()
                            .child(
                                input()
                                    .value(move || conditional_threshold_draft.get())
                                    .placeholder(locale.tr(
                                        "Threshold, text, or =formula",
                                        "输入阈值、关键词或 =公式",
                                        "輸入門檻值、關鍵字或 =公式",
                                    ))
                                    .placeholder_color(base.fg_muted)
                                    .caret_color(base.primary)
                                    .text_size(px(11.5))
                                    .text_color(base.fg)
                                    .w_full()
                                    .on_change(move |value: &str| {
                                        conditional_threshold_draft.set(value.to_owned());
                                    })
                                    .on_key_press(move |key: &str| {
                                        if key == "Escape" {
                                            dock_popover.set(OfficeDockPopover::None);
                                        }
                                    })
                                    .on_submit(move |value: &str| {
                                        let trimmed = value.trim().to_owned();
                                        if trimmed.is_empty() {
                                            return;
                                        }
                                        dock_popover.set(OfficeDockPopover::None);
                                        submit_bridge.send(OfficeUiCommand::ApplyEdits(vec![
                                            OfficeEditOperation::XlsxAddConditionalFormat {
                                                sheet_index,
                                                range_a1: submit_range.clone(),
                                                rule_type: "cellIs".to_owned(),
                                                operator: Some("greaterThan".to_owned()),
                                                formulas: vec![trimmed],
                                                fill_color: Some("#FFF2CC".to_owned()),
                                                text_color: Some("#7F6000".to_owned()),
                                                bold: Some(true),
                                                italic: None,
                                            },
                                        ]));
                                    }),
                            ),
                    ),
                );

            for (operator, label) in [
                (
                    "greaterThan",
                    locale.tr("Greater than", "大于阈值", "大於門檻"),
                ),
                (
                    "greaterThanOrEqual",
                    locale.tr("At least", "大于或等于阈值", "大於或等於門檻"),
                ),
                ("lessThan", locale.tr("Less than", "小于阈值", "小於門檻")),
                (
                    "lessThanOrEqual",
                    locale.tr("At most", "小于或等于阈值", "小於或等於門檻"),
                ),
            ] {
                let bridge = Arc::clone(&bridge);
                let range = range.clone();
                let operator = operator.to_owned();
                card = card.child(popover_item_btn(label, theme, move || {
                    let val = threshold.get_untracked().trim().to_owned();
                    if val.is_empty() {
                        return;
                    }
                    dock_popover.set(OfficeDockPopover::None);
                    bridge.send(OfficeUiCommand::ApplyEdits(vec![
                        OfficeEditOperation::XlsxAddConditionalFormat {
                            sheet_index,
                            range_a1: range.clone(),
                            rule_type: "cellIs".to_owned(),
                            operator: Some(operator.clone()),
                            formulas: vec![val],
                            fill_color: Some("#FFF2CC".to_owned()),
                            text_color: Some("#7F6000".to_owned()),
                            bold: Some(true),
                            italic: None,
                        },
                    ]));
                }));
            }

            let contains_bridge = Arc::clone(&bridge);
            let contains_range = range.clone();
            card = card.child(popover_item_btn(
                locale.tr("Contains text", "包含关键词", "包含關鍵字"),
                theme,
                move || {
                    let val = threshold.get_untracked().trim().to_owned();
                    if val.is_empty() {
                        return;
                    }
                    dock_popover.set(OfficeDockPopover::None);
                    contains_bridge.send(OfficeUiCommand::ApplyEdits(vec![
                        OfficeEditOperation::XlsxAddConditionalFormat {
                            sheet_index,
                            range_a1: contains_range.clone(),
                            rule_type: "containsText".to_owned(),
                            operator: None,
                            formulas: vec![val],
                            fill_color: Some("#DDEBF7".to_owned()),
                            text_color: Some("#1F4E79".to_owned()),
                            bold: Some(true),
                            italic: None,
                        },
                    ]));
                },
            ));

            let duplicate_bridge = Arc::clone(&bridge);
            let duplicate_range = range_a1.clone();
            card = card.child(popover_item_btn(
                locale.tr("Highlight duplicate values", "标出重复值", "標示重複值"),
                theme,
                move || {
                    dock_popover.set(OfficeDockPopover::None);
                    duplicate_bridge.send(OfficeUiCommand::ApplyEdits(vec![
                        OfficeEditOperation::XlsxAddConditionalFormat {
                            sheet_index,
                            range_a1: duplicate_range.clone(),
                            rule_type: "duplicateValues".to_owned(),
                            operator: None,
                            formulas: Vec::new(),
                            fill_color: Some("#FCE4D6".to_owned()),
                            text_color: Some("#9C0006".to_owned()),
                            bold: Some(true),
                            italic: None,
                        },
                    ]));
                },
            ));

            let avg_bridge = Arc::clone(&bridge);
            let avg_range = range_a1.clone();
            card = card.child(popover_item_btn(
                locale.tr("Above average", "高于平均值", "高於平均值"),
                theme,
                move || {
                    dock_popover.set(OfficeDockPopover::None);
                    avg_bridge.send(OfficeUiCommand::ApplyEdits(vec![
                        OfficeEditOperation::XlsxAddConditionalFormat {
                            sheet_index,
                            range_a1: avg_range.clone(),
                            rule_type: "aboveAverage".to_owned(),
                            operator: None,
                            formulas: Vec::new(),
                            fill_color: Some("#C6EFCE".to_owned()),
                            text_color: Some("#006100".to_owned()),
                            bold: Some(true),
                            italic: None,
                        },
                    ]));
                },
            ));

            let clear_sel_bridge = Arc::clone(&bridge);
            let clear_sel_range = range_a1;
            card = card.child(popover_item_btn(
                locale.tr(
                    "Clear rules in selection",
                    "清除选区条件格式",
                    "清除選區條件格式",
                ),
                theme,
                move || {
                    dock_popover.set(OfficeDockPopover::None);
                    clear_sel_bridge.send(OfficeUiCommand::ApplyEdits(vec![
                        OfficeEditOperation::XlsxClearConditionalFormats {
                            sheet_index,
                            range_a1: Some(clear_sel_range.clone()),
                        },
                    ]));
                },
            ));

            let clear_bridge = bridge;
            card = card.child(popover_item_btn(
                locale.tr(
                    "Clear rules on sheet",
                    "清除本表条件格式",
                    "清除本表條件格式",
                ),
                theme,
                move || {
                    dock_popover.set(OfficeDockPopover::None);
                    clear_bridge.send(OfficeUiCommand::ApplyEdits(vec![
                        OfficeEditOperation::XlsxClearConditionalFormats {
                            sheet_index,
                            range_a1: None,
                        },
                    ]));
                },
            ));
            card.into_element()
        }
        OfficeDockPopover::XlsxSheetOps => {
            let sheet_count = snap
                .document
                .as_ref()
                .and_then(|document| match &document.summary {
                    OfficeFormatSummary::Xlsx(summary) => Some(summary.sheets.len()),
                    _ => None,
                })
                .unwrap_or_default();
            let mut card = popover_card_shell(224.0, theme);
            if sheet_idx > 0 {
                let bridge = Arc::clone(&bridge);
                card = card.child(popover_item_btn(
                    locale.tr("Move sheet left", "工作表左移", "工作表左移"),
                    theme,
                    move || {
                        dock_popover.set(OfficeDockPopover::None);
                        bridge.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::XlsxMoveSheet {
                                from_index: sheet_idx,
                                to_index: sheet_idx - 1,
                            },
                        ]));
                    },
                ));
            }
            if sheet_idx + 1 < sheet_count {
                let bridge = Arc::clone(&bridge);
                card = card.child(popover_item_btn(
                    locale.tr("Move sheet right", "工作表右移", "工作表右移"),
                    theme,
                    move || {
                        dock_popover.set(OfficeDockPopover::None);
                        bridge.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::XlsxMoveSheet {
                                from_index: sheet_idx,
                                to_index: sheet_idx + 1,
                            },
                        ]));
                    },
                ));
            }
            let duplicate_bridge = bridge;
            card = card.child(popover_item_btn(
                locale.tr("Duplicate sheet", "复制工作表", "複製工作表"),
                theme,
                move || {
                    dock_popover.set(OfficeDockPopover::None);
                    duplicate_bridge.send(OfficeUiCommand::ApplyEdits(vec![
                        OfficeEditOperation::XlsxDuplicateSheet {
                            sheet_index: sheet_idx,
                            new_name: None,
                        },
                    ]));
                },
            ));
            card.into_element()
        }
        OfficeDockPopover::XlsxFreezePanes => {
            let cur_frozen_rows = snap
                .xlsx_viewport
                .as_ref()
                .map(|v| v.frozen_rows)
                .unwrap_or(0);
            let cur_frozen_cols = snap
                .xlsx_viewport
                .as_ref()
                .map(|v| v.frozen_cols)
                .unwrap_or(0);
            let sel_anchor = snap.selection.as_ref().map(|s| s.anchor.as_str());
            let (sel_r, sel_c) = active_xlsx_row_col_zero_based(snap);
            let (target_r, target_c, cell_label) =
                crate::xlsx_grid::plan_xlsx_freeze_panes_for_selection(sel_anchor);

            let cell_freeze_label = if sel_r == 0 && sel_c == 0 {
                let base_lbl = locale.tr(
                    "Freeze row 1 & col A (at B2)",
                    "冻结首行与首列 (B2：1行·1列)",
                    "凍結首列與首欄 (B2：1列·1欄)",
                );
                if (cur_frozen_rows, cur_frozen_cols) == (1, 1) {
                    format!("✓ {base_lbl}")
                } else {
                    base_lbl.to_owned()
                }
            } else {
                let base_lbl = match (target_r, target_c) {
                    (r, c) if r > 0 && c > 0 => locale.tr_fmt(
                        "Freeze at {cell} ({r} rows, {c} cols)",
                        "按当前格冻结 ({cell}：前{r}行·前{c}列)",
                        "按目前格凍結 ({cell}：前{r}列·前{c}欄)",
                        &[
                            ("cell", cell_label),
                            ("r", r.to_string()),
                            ("c", c.to_string()),
                        ],
                    ),
                    (r, 0) => locale.tr_fmt(
                        "Freeze above {cell} ({r} rows)",
                        "按当前格冻结 ({cell}：前 {r} 行)",
                        "按目前格凍結 ({cell}：前 {r} 列)",
                        &[("cell", cell_label), ("r", r.to_string())],
                    ),
                    (_, c) => locale.tr_fmt(
                        "Freeze left of {cell} ({c} cols)",
                        "按当前格冻结 ({cell}：前 {c} 列)",
                        "按目前格凍結 ({cell}：前 {c} 欄)",
                        &[("cell", cell_label), ("c", c.to_string())],
                    ),
                };
                if (cur_frozen_rows, cur_frozen_cols) == (target_r, target_c) {
                    format!("✓ {base_lbl}")
                } else {
                    base_lbl
                }
            };

            let top_row_lbl = {
                let raw = locale.tr("Freeze top row", "冻结首行", "凍結首列");
                if (cur_frozen_rows, cur_frozen_cols) == (1, 0) {
                    format!("✓ {raw}")
                } else {
                    raw.to_owned()
                }
            };
            let first_col_lbl = {
                let raw = locale.tr("Freeze first column", "冻结首列", "凍結首欄");
                if (cur_frozen_rows, cur_frozen_cols) == (0, 1) {
                    format!("✓ {raw}")
                } else {
                    raw.to_owned()
                }
            };

            let b_sel_freeze = Arc::clone(&bridge);
            let b_top_row = Arc::clone(&bridge);
            let b_first_col = Arc::clone(&bridge);

            let mut menu = popover_card_shell(252.0, theme)
                .child(popover_item_btn(&cell_freeze_label, theme, move || {
                    dock_popover.set(OfficeDockPopover::None);
                    b_sel_freeze.send(OfficeUiCommand::ApplyEdits(vec![
                        OfficeEditOperation::XlsxSetFreezePanes {
                            sheet_index: sheet_idx,
                            frozen_rows: target_r,
                            frozen_cols: target_c,
                        },
                    ]));
                }))
                .child(popover_item_btn(&top_row_lbl, theme, move || {
                    dock_popover.set(OfficeDockPopover::None);
                    b_top_row.send(OfficeUiCommand::ApplyEdits(vec![
                        OfficeEditOperation::XlsxSetFreezePanes {
                            sheet_index: sheet_idx,
                            frozen_rows: 1,
                            frozen_cols: 0,
                        },
                    ]));
                }))
                .child(popover_item_btn(&first_col_lbl, theme, move || {
                    dock_popover.set(OfficeDockPopover::None);
                    b_first_col.send(OfficeUiCommand::ApplyEdits(vec![
                        OfficeEditOperation::XlsxSetFreezePanes {
                            sheet_index: sheet_idx,
                            frozen_rows: 0,
                            frozen_cols: 1,
                        },
                    ]));
                }));

            if cur_frozen_rows > 0 || cur_frozen_cols > 0 {
                let b_unfreeze = bridge;
                menu = menu.child(popover_item_btn(
                    locale.tr("Unfreeze panes", "取消冻结窗格", "取消凍結窗格"),
                    theme,
                    move || {
                        dock_popover.set(OfficeDockPopover::None);
                        b_unfreeze.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::XlsxSetFreezePanes {
                                sheet_index: sheet_idx,
                                frozen_rows: 0,
                                frozen_cols: 0,
                            },
                        ]));
                    },
                ));
            }
            menu.into_element()
        }
        OfficeDockPopover::PptxInsertShape => {
            let slide_idx = snap.active_page_or_slide;
            let mut col = popover_card_shell(196.0, theme);
            for (preset, text_seed, label) in [
                (
                    "roundRect",
                    "核心结论",
                    locale.tr("Rounded card", "圆角卡片矩形", "圓角卡片矩形"),
                ),
                (
                    "rect",
                    "模块标题",
                    locale.tr("Rectangle", "标准矩形", "標準矩形"),
                ),
                (
                    "ellipse",
                    "重点",
                    locale.tr("Ellipse badge", "椭圆节点", "橢圓節點"),
                ),
                (
                    "rightArrow",
                    "演进方向",
                    locale.tr("Right arrow", "流向箭头", "流向箭頭"),
                ),
            ] {
                let b = Arc::clone(&bridge);
                let p = preset.to_owned();
                let seed = text_seed.to_owned();
                col = col.child(popover_item_btn(label, theme, move || {
                    dock_popover.set(OfficeDockPopover::None);
                    b.send(OfficeUiCommand::ApplyEdits(vec![
                        OfficeEditOperation::PptxAddPresetShape {
                            slide_index: slide_idx,
                            geometry: p.clone(),
                            text: Some(seed.clone()),
                            fill_color: Some("#EEF2FF".to_owned()),
                        },
                    ]));
                }));
            }
            col.into_element()
        }
    };

    view()
        .absolute()
        .left(px(0.0))
        .right(px(0.0))
        .bottom(px(56.0))
        .pointer_events(PointerEvents::BoxNone)
        .flex_row()
        .justify_center()
        .child(card)
        .into_element()
}

// ---------------------------------------------------------------------------
// Concentric Pod Building Blocks & State Helpers
// ---------------------------------------------------------------------------

fn toggle_dock_popover(
    dock_popover: Signal<OfficeDockPopover>,
    target: OfficeDockPopover,
    ai_popover_open: Signal<bool>,
    note_popover_open: Signal<bool>,
) {
    ai_popover_open.set(false);
    note_popover_open.set(false);
    if dock_popover.get_untracked() == target {
        dock_popover.set(OfficeDockPopover::None);
    } else {
        dock_popover.set(target);
    }
}

fn floating_pod_shell(theme: OfficeTheme) -> nsh_core::element::View {
    vibex_nsh_ui::floating_pod_shell(theme.spatial)
}

fn sub_well(theme: OfficeTheme) -> nsh_core::element::View {
    vibex_nsh_ui::sub_well(theme.spatial)
}

fn pod_icon_btn_with_tip(
    icon: nsh_core::element::ImageSrc,
    tip: &'static str,
    active: bool,
    disabled: bool,
    theme: OfficeTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    vibex_nsh_ui::pod_icon_btn_with_tip(icon, tip, active, disabled, theme.spatial, on_press)
}

fn pod_icon_btn(
    icon: nsh_core::element::ImageSrc,
    active: bool,
    disabled: bool,
    theme: OfficeTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    vibex_nsh_ui::pod_icon_btn(icon, active, disabled, theme.spatial, on_press)
}

fn pod_text_btn(
    label: impl Into<String>,
    icon: Option<nsh_core::element::ImageSrc>,
    active: bool,
    disabled: bool,
    theme: OfficeTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    vibex_nsh_ui::pod_text_btn(label, icon, active, disabled, theme.spatial, on_press)
}

#[allow(clippy::too_many_arguments)]
fn pod_monogram_btn(
    glyph: &'static str,
    bold_glyph: bool,
    italic_glyph: bool,
    underline_glyph: bool,
    active: bool,
    disabled: bool,
    theme: OfficeTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    vibex_nsh_ui::pod_monogram_btn(
        glyph,
        bold_glyph,
        italic_glyph,
        underline_glyph,
        active,
        disabled,
        theme.spatial,
        on_press,
    )
}

fn render_ai_pod_trigger(
    label: &str,
    ai_popover_open: Signal<bool>,
    note_popover_open: Signal<bool>,
    dock_popover: Signal<OfficeDockPopover>,
    theme: OfficeTheme,
) -> AnyElement {
    let is_open = ai_popover_open.get();
    vibex_nsh_ui::ai_pod_button(label, is_open, theme.spatial, move || {
        dock_popover.set(OfficeDockPopover::None);
        note_popover_open.set(false);
        ai_popover_open.set(!ai_popover_open.get_untracked());
    })
}

fn popover_card_shell(width: f32, theme: OfficeTheme) -> nsh_core::element::View {
    vibex_nsh_ui::popover_card_shell(width, theme.spatial)
}

fn popover_item_btn(label: &str, theme: OfficeTheme, on_press: impl Fn() + 'static) -> AnyElement {
    vibex_nsh_ui::popover_item_btn(label, theme.spatial, on_press)
}

struct ActiveDocxParaMeta {
    anchor: String,
    heading_level: Option<u8>,
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
}

fn active_docx_paragraph_state(snap: &OfficeUiSnapshot) -> Option<ActiveDocxParaMeta> {
    let blocks = &snap.outline.as_ref()?.docx_blocks;
    let selected_anchor = snap.selection.as_ref().map(|s| s.anchor.as_str());
    selected_anchor
        .and_then(|target| {
            blocks.iter().find_map(|b| match b {
                OfficeDocxFlowBlock::Paragraph {
                    anchor,
                    heading_level,
                    bold,
                    italic,
                    underline,
                    strike,
                    ..
                } if anchor == target => Some(ActiveDocxParaMeta {
                    anchor: anchor.clone(),
                    heading_level: *heading_level,
                    bold: *bold,
                    italic: *italic,
                    underline: *underline,
                    strike: *strike,
                }),
                _ => None,
            })
        })
        .or_else(|| {
            blocks.iter().find_map(|b| match b {
                OfficeDocxFlowBlock::Paragraph {
                    anchor,
                    heading_level,
                    bold,
                    italic,
                    underline,
                    strike,
                    ..
                } => Some(ActiveDocxParaMeta {
                    anchor: anchor.clone(),
                    heading_level: *heading_level,
                    bold: *bold,
                    italic: *italic,
                    underline: *underline,
                    strike: *strike,
                }),
                _ => None,
            })
        })
}

pub(crate) fn active_xlsx_range_a1(snap: &OfficeUiSnapshot) -> String {
    snap.selection
        .as_ref()
        .map(|s| {
            s.anchor
                .rsplit_once('!')
                .map(|(_, coord)| coord.to_owned())
                .unwrap_or_else(|| s.anchor.clone())
        })
        .filter(|c| !c.is_empty())
        .unwrap_or_else(|| "A1".to_owned())
}

fn active_xlsx_row_col_zero_based(snap: &OfficeUiSnapshot) -> (u32, u32) {
    let range = active_xlsx_range_a1(snap);
    let head = range
        .split(':')
        .next()
        .unwrap_or("A1")
        .trim_start_matches('$');
    let mut col: u32 = 0;
    let mut seen_letter = false;
    let mut digits = String::new();
    for ch in head.chars() {
        if ch.is_ascii_alphabetic() && digits.is_empty() {
            seen_letter = true;
            col = col * 26 + u32::from(ch.to_ascii_uppercase() as u8 - b'A' + 1);
        } else if ch.is_ascii_digit() {
            digits.push(ch);
        }
    }
    let col_idx = if seen_letter {
        col.saturating_sub(1)
    } else {
        0
    };
    let row_idx = digits
        .parse::<u32>()
        .ok()
        .and_then(|r| r.checked_sub(1))
        .unwrap_or(0);
    (row_idx, col_idx)
}

fn active_xlsx_cell_state(snap: &OfficeUiSnapshot) -> Option<&vibex_core::OfficeViewportCell> {
    let (row, col) = active_xlsx_row_col_zero_based(snap);
    snap.xlsx_viewport
        .as_ref()?
        .cells
        .iter()
        .find(|c| c.row == row && c.col == col)
}
