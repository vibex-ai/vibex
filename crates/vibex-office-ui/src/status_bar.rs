//! Bottom Concentric Floating Capsules (`status_bar.rs`):
//! - Bottom-Left (XLSX / ODS): Worksheet Switcher & Selection Quick-Sum Capsule
//! - Bottom-Center: Concentric Mode-Adaptive Tool Pod (`阅读` / `审阅` / `编辑`)
//!   with trailing tonal-accent AI Co-Authoring action
//! - Bottom-Right: Font-Substitution Trigger + Zoom Stepper Capsule (`[ − 100% + ]`)

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use nsh_base::{button, input};
use nsh_core::prelude::*;
use vibex_core::{
    OfficeColumnFilterSummary, OfficeColumnFilterValue, OfficeDocumentSnapshot,
    OfficeDocxFlowBlock, OfficeEditOperation, OfficeEngineFamily, OfficeExportFormat,
    OfficeFormatSummary, OfficeSheetViewport, OfficeXlsxSortKey,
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
    DocxTextFormat,
    DocxInsertHub,
    DocxInsertImage,
    DocxHyperlink,
    DocxFootnote,
    DocxPageSetup,
    DocxTableStyle,
    XlsxFillColor,
    XlsxNumberFormat,
    XlsxColumnFilter,
    XlsxDataOps,
    XlsxHyperlink,
    XlsxMultiSort,
    XlsxSplitColumns,
    XlsxComment,
    XlsxDataValidation,
    XlsxValidationPick,
    XlsxInsertChart,
    XlsxFreezePanes,
    XlsxConditionalFormatting,
    XlsxSheetOps,
    PptxInsertShape,
    PptxInsertImage,
    PptxInsertTable,
    PptxSlideLayout,
    PptxSlideBackground,
}

/// Ephemeral drafts for Batch 4 PPTX authoring popovers (workspace image
/// insertion and custom native table dimensions).
#[derive(Clone, Copy)]
pub struct PptxAuthorToolPopoverState {
    pub image_path_draft: Signal<String>,
    pub image_width_pt: Signal<u16>,
    pub table_rows: Signal<usize>,
    pub table_cols: Signal<usize>,
}

/// Ephemeral drafts for Batch 3 DOCX authoring popovers (image insertion,
/// hyperlinks, footnotes/endnotes, page setup, header/footer, and table styles).
#[derive(Clone, Copy)]
pub struct DocxAuthorToolPopoverState {
    pub image_path_draft: Signal<String>,
    pub image_alt_draft: Signal<String>,
    pub image_width_pt: Signal<u16>,
    pub hyperlink_url_draft: Signal<String>,
    pub hyperlink_label_draft: Signal<String>,
    pub footnote_is_endnote: Signal<bool>,
    pub footnote_text_draft: Signal<String>,
    pub header_text_draft: Signal<String>,
    pub footer_text_draft: Signal<String>,
    pub footer_page_numbers: Signal<bool>,
    pub table_style_target: Signal<Option<(String, usize, usize)>>,
    pub table_style_scope: Signal<SharedString>,
}

/// Ephemeral drafts for the XLSX cell hyperlink editor popover.
#[derive(Clone, Copy)]
pub struct XlsxHyperlinkPopoverState {
    pub url_draft: Signal<String>,
    pub label_draft: Signal<String>,
}

/// Ephemeral drafts for Batch 2 XLSX data tool popovers (multi-key sort,
/// text-to-columns, cell comments, dropdown data validation, and charts).
#[derive(Clone, Copy)]
pub struct XlsxDataToolPopoverState {
    pub comment_draft: Signal<String>,
    pub validation_options_draft: Signal<String>,
    pub split_delimiter_draft: Signal<String>,
    pub split_merge_consecutive: Signal<bool>,
    pub sort_has_header: Signal<bool>,
    pub sort_col_1: Signal<u32>,
    pub sort_asc_1: Signal<bool>,
    pub sort_col_2: Signal<Option<u32>>,
    pub sort_asc_2: Signal<bool>,
    pub chart_kind: Signal<SharedString>,
    pub chart_title_draft: Signal<String>,
}

/// Cached checked-values draft keyed by `(sheet_index, col, doc_version)` for the
/// interactive column value filter checklist popover.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XlsxFilterCheckedDraft {
    pub sheet_index: usize,
    pub col: u32,
    pub doc_version: String,
    pub values: Vec<String>,
}

/// Ephemeral client-side signals driving the interactive XLSX per-column value
/// filter checklist popover without mutating the workbook until "Apply".
#[derive(Clone, Copy)]
pub struct XlsxFilterPopoverState {
    pub search_draft: Signal<String>,
    pub target_col: Signal<u32>,
    pub checked_draft: Signal<Option<XlsxFilterCheckedDraft>>,
}

#[allow(clippy::too_many_arguments)]
pub fn render_bottom_floating_dock(
    snap: &OfficeUiSnapshot,
    doc: &OfficeDocumentSnapshot,
    theme: OfficeTheme,
    dock_popover: Signal<OfficeDockPopover>,
    filter_state: XlsxFilterPopoverState,
    docx_tools: DocxAuthorToolPopoverState,
    format_painter_source: Signal<Option<(usize, String)>>,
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
        filter_state,
        docx_tools,
        format_painter_source,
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

    let sheet_names: Vec<(usize, String, Option<String>)> = match &doc.summary {
        OfficeFormatSummary::Xlsx(x) => x
            .sheets
            .iter()
            .map(|s| (s.index, s.name.clone(), s.tab_color.clone()))
            .collect(),
        OfficeFormatSummary::Ods(o) => o
            .sheet_names
            .iter()
            .cloned()
            .enumerate()
            .map(|(i, n)| (i, n, None))
            .collect(),
        _ => Vec::new(),
    };
    let sheet_count = sheet_names.len();
    let active_sheet_name = sheet_names
        .iter()
        .find(|(i, _, _)| *i == snap.active_sheet_index)
        .map(|(_, n, _)| n.clone())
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
    for (idx, name, tab_color_opt) in sheet_names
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
                            .placeholder(locale.tr("Sheet", "工作表", "工作表"))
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
            let parsed_tab_rgb = tab_color_opt.as_deref().and_then(parse_hex_u32);
            let mut tab_el = view()
                .relative()
                .overflow_hidden()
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
                );
            if let Some(tab_rgb) = parsed_tab_rgb {
                tab_el = tab_el.child(
                    view()
                        .absolute()
                        .left(px(4.0))
                        .right(px(4.0))
                        .bottom(px(0.5))
                        .h(px(2.5))
                        .rounded(px(1.5))
                        .bg(rgb(tab_rgb))
                        .pointer_events(PointerEvents::None),
                );
            }
            tabs_well = tabs_well.child(tab_el);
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

    if let Some(stats) = snap.xlsx_selection_stats.as_ref().or_else(|| {
        snap.xlsx_viewport
            .as_ref()
            .and_then(|vp| vp.selection_stats.as_ref())
    }) && stats.non_empty_count > 1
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

#[allow(clippy::too_many_arguments)]
fn render_center_tool_pod(
    snap: &OfficeUiSnapshot,
    doc: &OfficeDocumentSnapshot,
    theme: OfficeTheme,
    dock_popover: Signal<OfficeDockPopover>,
    filter_state: XlsxFilterPopoverState,
    docx_tools: DocxAuthorToolPopoverState,
    format_painter_source: Signal<Option<(usize, String)>>,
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
            filter_state,
            docx_tools,
            format_painter_source,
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
            let b_png = Arc::clone(&bridge);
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
                ))
                .child(pod_icon_btn_with_tip(
                    icons::download(),
                    locale.tr("Export slide PNG", "导出当前页 PNG", "匯出目前頁 PNG"),
                    false,
                    snap.busy,
                    theme,
                    move || {
                        b_png.send(OfficeUiCommand::ExportArtifact(OfficeExportFormat::Png));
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

#[allow(clippy::too_many_arguments)]
fn render_edit_mode_pod(
    snap: &OfficeUiSnapshot,
    doc: &OfficeDocumentSnapshot,
    theme: OfficeTheme,
    dock_popover: Signal<OfficeDockPopover>,
    filter_state: XlsxFilterPopoverState,
    docx_tools: DocxAuthorToolPopoverState,
    format_painter_source: Signal<Option<(usize, String)>>,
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
            let (slide_total, slide_hidden, has_layouts) = match &doc.summary {
                OfficeFormatSummary::Pptx(p) => (
                    p.slide_count,
                    p.slides.get(slide_idx).is_some_and(|s| s.hidden),
                    !p.layouts.is_empty(),
                ),
                _ => (snap.rendered_pages.len(), false, false),
            };
            let b_add_slide = Arc::clone(&bridge);
            let b_tb = Arc::clone(&bridge);
            let b_hide = Arc::clone(&bridge);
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
                        let seed = locale.tr(
                            "Enter title or key points",
                            "输入标题或要点",
                            "輸入標題或要點",
                        );
                        b_tb.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::PptxAddTextBox {
                                slide_index: slide_idx,
                                text: seed.to_owned(),
                            },
                        ]));
                    },
                ))
                .child(pod_text_btn(
                    locale.tr("Shapes", "形状", "圖案"),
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
                .child(pod_text_btn(
                    locale.tr("Image", "插图", "插圖"),
                    Some(icons::upload()),
                    dock_popover.get() == OfficeDockPopover::PptxInsertImage,
                    snap.busy,
                    theme,
                    move || {
                        toggle_dock_popover(
                            dock_popover,
                            OfficeDockPopover::PptxInsertImage,
                            ai_popover_open,
                            note_popover_open,
                        )
                    },
                ))
                .child(pod_text_btn(
                    locale.tr("Table", "表格", "表格"),
                    Some(icons::calendar_grid()),
                    dock_popover.get() == OfficeDockPopover::PptxInsertTable,
                    snap.busy,
                    theme,
                    move || {
                        toggle_dock_popover(
                            dock_popover,
                            OfficeDockPopover::PptxInsertTable,
                            ai_popover_open,
                            note_popover_open,
                        )
                    },
                ));

            if has_layouts {
                author_well = author_well.child(pod_text_btn(
                    locale.tr("Layout ▾", "版式 ▾", "版面 ▾"),
                    Some(icons::layout_dashboard()),
                    dock_popover.get() == OfficeDockPopover::PptxSlideLayout,
                    snap.busy,
                    theme,
                    move || {
                        toggle_dock_popover(
                            dock_popover,
                            OfficeDockPopover::PptxSlideLayout,
                            ai_popover_open,
                            note_popover_open,
                        )
                    },
                ));
            }

            author_well = author_well
                .child(pod_text_btn(
                    locale.tr("Backdrop ▾", "背景 ▾", "背景 ▾"),
                    Some(icons::palette()),
                    dock_popover.get() == OfficeDockPopover::PptxSlideBackground,
                    snap.busy,
                    theme,
                    move || {
                        toggle_dock_popover(
                            dock_popover,
                            OfficeDockPopover::PptxSlideBackground,
                            ai_popover_open,
                            note_popover_open,
                        )
                    },
                ))
                .child(pod_icon_btn_with_tip(
                    if slide_hidden {
                        icons::eye()
                    } else {
                        icons::eye_off()
                    },
                    if slide_hidden {
                        locale.tr("Show slide", "取消隐藏此页", "取消隱藏此頁")
                    } else {
                        locale.tr("Hide slide", "隐藏此页", "隱藏此頁")
                    },
                    slide_hidden,
                    snap.busy,
                    theme,
                    move || {
                        b_hide.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::PptxSetSlideHidden {
                                slide_index: slide_idx,
                                hidden: !slide_hidden,
                            },
                        ]));
                    },
                ))
                .child(pod_icon_btn_with_tip(
                    icons::copy(),
                    locale.tr("Duplicate slide", "复制当前页", "複製目前頁"),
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
                author_well = author_well.child(pod_icon_btn_with_tip(
                    icons::trash(),
                    locale.tr("Delete slide", "删除当前页", "刪除目前頁"),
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
            let b_png = Arc::clone(&bridge);
            let in_wall = snap.pptx_layout == OfficePptxViewLayout::SlideWall;
            let view_well = sub_well(theme)
                .child(pod_icon_btn_with_tip(
                    icons::message_square(),
                    locale.tr("Speaker notes", "演讲者备注", "講者備忘稿"),
                    snap.speaker_notes_open,
                    false,
                    theme,
                    move || b_notes.send(OfficeUiCommand::ToggleSpeakerNotes),
                ))
                .child(pod_icon_btn_with_tip(
                    icons::calendar_grid(),
                    locale.tr("Slide wall", "分镜墙", "分鏡牆"),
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
                ))
                .child(pod_icon_btn_with_tip(
                    icons::download(),
                    locale.tr("Export slide PNG", "导出当前页 PNG", "匯出目前頁 PNG"),
                    false,
                    snap.busy,
                    theme,
                    move || {
                        b_png.send(OfficeUiCommand::ExportArtifact(OfficeExportFormat::Png));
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
                                text_color: None,
                                highlight_color: None,
                                font_size_pt: None,
                                line_spacing_pct: None,
                                indent_delta: None,
                                clear_formatting: false,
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
                                text_color: None,
                                highlight_color: None,
                                font_size_pt: None,
                                line_spacing_pct: None,
                                indent_delta: None,
                                clear_formatting: false,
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
                                text_color: None,
                                highlight_color: None,
                                font_size_pt: None,
                                line_spacing_pct: None,
                                indent_delta: None,
                                clear_formatting: false,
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
                                text_color: None,
                                highlight_color: None,
                                font_size_pt: None,
                                line_spacing_pct: None,
                                indent_delta: None,
                                clear_formatting: false,
                            },
                        ]));
                    },
                ))
                .child(pod_text_btn(
                    locale.tr("Format ▾", "排版与配色 ▾", "排版與配色 ▾"),
                    Some(icons::palette()),
                    dock_popover.get() == OfficeDockPopover::DocxTextFormat,
                    snap.busy,
                    theme,
                    move || {
                        toggle_dock_popover(
                            dock_popover,
                            OfficeDockPopover::DocxTextFormat,
                            ai_popover_open,
                            note_popover_open,
                        );
                    },
                ));

            let b_bull = Arc::clone(&bridge);
            let a_bull = para_anchor.clone();
            let b_num = Arc::clone(&bridge);
            let a_num = para_anchor.clone();
            let b_del_p = Arc::clone(&bridge);
            let a_del_p = para_anchor;
            let (cur_hdr, cur_ftr, cur_pnum) = match &doc.summary {
                OfficeFormatSummary::Docx(d) => (
                    d.header_text.clone().unwrap_or_default(),
                    d.footer_text.clone().unwrap_or_default(),
                    d.has_page_numbers,
                ),
                _ => (String::new(), String::new(), false),
            };
            let insert_active = matches!(
                dock_popover.get(),
                OfficeDockPopover::DocxInsertHub
                    | OfficeDockPopover::DocxInsertImage
                    | OfficeDockPopover::DocxHyperlink
                    | OfficeDockPopover::DocxFootnote
            );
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
                    locale.tr("Insert ▾", "插入 ▾", "插入 ▾"),
                    Some(icons::plus()),
                    insert_active,
                    snap.busy,
                    theme,
                    move || {
                        toggle_dock_popover(
                            dock_popover,
                            OfficeDockPopover::DocxInsertHub,
                            ai_popover_open,
                            note_popover_open,
                        );
                    },
                ))
                .child(pod_text_btn(
                    locale.tr("Page ▾", "页面与页眉 ▾", "頁面與頁首 ▾"),
                    Some(icons::sliders()),
                    dock_popover.get() == OfficeDockPopover::DocxPageSetup,
                    snap.busy,
                    theme,
                    move || {
                        docx_tools.header_text_draft.set(cur_hdr.clone());
                        docx_tools.footer_text_draft.set(cur_ftr.clone());
                        docx_tools.footer_page_numbers.set(cur_pnum);
                        toggle_dock_popover(
                            dock_popover,
                            OfficeDockPopover::DocxPageSetup,
                            ai_popover_open,
                            note_popover_open,
                        );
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
            let cur_underline = cell_state.map(|c| c.underline).unwrap_or(false);
            let cur_strike = cell_state.map(|c| c.strikethrough).unwrap_or(false);
            let cur_wrap = cell_state.map(|c| c.wrap_text).unwrap_or(false);
            let cur_border = cell_state.map(|c| c.has_border).unwrap_or(false);
            let painter_active = format_painter_source.get().is_some();

            let b_bold = Arc::clone(&bridge);
            let r_bold = range_a1.clone();
            let b_italic = Arc::clone(&bridge);
            let r_italic = range_a1.clone();
            let b_under = Arc::clone(&bridge);
            let r_under = range_a1.clone();
            let b_strike = Arc::clone(&bridge);
            let r_strike = range_a1.clone();
            let r_painter = range_a1.clone();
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
                                underline: None,
                                strikethrough: None,
                                font_size_pt: None,
                                text_color: None,
                                fill_color: None,
                                border_preset: None,
                                horizontal_align: None,
                                vertical_align: None,
                                wrap_text: None,
                                clear_formatting: false,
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
                                underline: None,
                                strikethrough: None,
                                font_size_pt: None,
                                text_color: None,
                                fill_color: None,
                                border_preset: None,
                                horizontal_align: None,
                                vertical_align: None,
                                wrap_text: None,
                                clear_formatting: false,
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
                            OfficeEditOperation::XlsxPatchRangeStyle {
                                sheet_index: sheet_idx,
                                range_a1: r_under.clone(),
                                bold: None,
                                italic: None,
                                underline: Some(!cur_underline),
                                strikethrough: None,
                                font_size_pt: None,
                                text_color: None,
                                fill_color: None,
                                border_preset: None,
                                horizontal_align: None,
                                vertical_align: None,
                                wrap_text: None,
                                clear_formatting: false,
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
                            OfficeEditOperation::XlsxPatchRangeStyle {
                                sheet_index: sheet_idx,
                                range_a1: r_strike.clone(),
                                bold: None,
                                italic: None,
                                underline: None,
                                strikethrough: Some(!cur_strike),
                                font_size_pt: None,
                                text_color: None,
                                fill_color: None,
                                border_preset: None,
                                horizontal_align: None,
                                vertical_align: None,
                                wrap_text: None,
                                clear_formatting: false,
                            },
                        ]));
                    },
                ))
                .child(pod_text_btn(
                    locale.tr("Painter", "格式刷", "格式刷"),
                    Some(icons::copy()),
                    painter_active,
                    snap.busy,
                    theme,
                    move || {
                        if format_painter_source.get_untracked().is_some() {
                            format_painter_source.set(None);
                        } else {
                            format_painter_source.set(Some((sheet_idx, r_painter.clone())));
                        }
                    },
                ))
                .child(pod_text_btn(
                    locale.tr("Style ▾", "外观 ▾", "外觀 ▾"),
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
                                underline: None,
                                strikethrough: None,
                                font_size_pt: None,
                                text_color: None,
                                fill_color: None,
                                border_preset: Some(preset.to_owned()),
                                horizontal_align: None,
                                vertical_align: None,
                                wrap_text: None,
                                clear_formatting: false,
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
                                underline: None,
                                strikethrough: None,
                                font_size_pt: None,
                                text_color: None,
                                fill_color: None,
                                border_preset: None,
                                horizontal_align: None,
                                vertical_align: None,
                                wrap_text: Some(!cur_wrap),
                                clear_formatting: false,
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
                                underline: None,
                                strikethrough: None,
                                font_size_pt: None,
                                text_color: None,
                                fill_color: None,
                                border_preset: None,
                                horizontal_align: Some(ak.clone()),
                                vertical_align: None,
                                wrap_text: None,
                                clear_formatting: false,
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

            let hidden_row_count = snap
                .xlsx_viewport
                .as_ref()
                .map_or(0, |v| v.hidden_rows.len());
            let auto_filter_on = snap.auto_filter_enabled
                || snap
                    .xlsx_viewport
                    .as_ref()
                    .is_some_and(|v| v.auto_filter_range.is_some());
            let filter_btn_active = hidden_row_count > 0
                || auto_filter_on
                || dock_popover.get() == OfficeDockPopover::XlsxColumnFilter;
            let filter_btn_label = if hidden_row_count > 0 {
                locale.tr_fmt(
                    "Filter ({n} hidden) ▾",
                    "筛选 (藏 {n} 行) ▾",
                    "篩選 (藏 {n} 列) ▾",
                    &[("n", hidden_row_count.to_string())],
                )
            } else if auto_filter_on {
                locale
                    .tr("Filter · On ▾", "筛选 · 开 ▾", "篩選 · 開 ▾")
                    .to_owned()
            } else {
                locale.tr("Filter ▾", "筛选 ▾", "篩選 ▾").to_owned()
            };
            let (_, sel_col_for_filter) = active_xlsx_row_col_zero_based(snap);
            let b_filter_opts = Arc::clone(&bridge);

            let data_well = sub_well(theme)
                .child(pod_text_btn(
                    filter_btn_label,
                    Some(icons::filter()),
                    filter_btn_active,
                    snap.busy,
                    theme,
                    move || {
                        let opening =
                            dock_popover.get_untracked() != OfficeDockPopover::XlsxColumnFilter;
                        if opening {
                            filter_state.target_col.set(sel_col_for_filter);
                            filter_state.search_draft.set(String::new());
                            b_filter_opts.send(OfficeUiCommand::RequestColumnFilterOptions {
                                sheet_index: sheet_idx,
                                col: sel_col_for_filter,
                            });
                        }
                        toggle_dock_popover(
                            dock_popover,
                            OfficeDockPopover::XlsxColumnFilter,
                            ai_popover_open,
                            note_popover_open,
                        );
                    },
                ))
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
                    locale.tr("Chart ▾", "图表 ▾", "圖表 ▾"),
                    Some(icons::bar_chart()),
                    dock_popover.get() == OfficeDockPopover::XlsxInsertChart,
                    snap.busy,
                    theme,
                    move || {
                        toggle_dock_popover(
                            dock_popover,
                            OfficeDockPopover::XlsxInsertChart,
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
#[allow(clippy::too_many_arguments)]
pub fn render_dock_popover_overlay(
    snap: &OfficeUiSnapshot,
    kind: OfficeDockPopover,
    dock_popover: Signal<OfficeDockPopover>,
    conditional_threshold_draft: Signal<String>,
    filter_state: XlsxFilterPopoverState,
    hyperlink_state: XlsxHyperlinkPopoverState,
    data_tools: XlsxDataToolPopoverState,
    docx_tools: DocxAuthorToolPopoverState,
    pptx_tools: PptxAuthorToolPopoverState,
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
        OfficeDockPopover::DocxTextFormat => {
            let anchor = active_docx_paragraph_state(snap)
                .map(|p| p.anchor)
                .unwrap_or_else(|| "p0".to_owned());
            let mut card = popover_card_shell(264.0, theme);

            // 1. Text color swatches
            let mut fg_row = view().w_full().flex_row().items_center().gap(px(5.0));
            for (hex_opt, swatch_rgb, label) in [
                (None, 0x000000u32, locale.tr("Auto", "默认", "預設")),
                (Some("#1E293B"), 0x1E293B, "Ink"),
                (Some("#DC2626"), 0xDC2626, "Red"),
                (Some("#D97706"), 0xD97706, "Amber"),
                (Some("#15803D"), 0x15803D, "Green"),
                (Some("#2563EB"), 0x2563EB, "Blue"),
                (Some("#7C3AED"), 0x7C3AED, "Violet"),
            ] {
                let b = Arc::clone(&bridge);
                let a = anchor.clone();
                let color_val = Some(hex_opt.unwrap_or("none").to_owned());
                let is_auto = hex_opt.is_none();
                let chip: AnyElement = if is_auto {
                    text(label)
                        .text_size(px(10.5))
                        .text_color(base.fg_secondary)
                        .into_element()
                } else {
                    view()
                        .size(px(16.0))
                        .rounded(px(4.5))
                        .bg(rgb(swatch_rgb))
                        .border_1()
                        .border_color(theme.paper_border)
                        .into_element()
                };
                fg_row = fg_row.child(
                    button()
                        .on_press(move || {
                            dock_popover.set(OfficeDockPopover::None);
                            b.send(OfficeUiCommand::ApplyEdits(vec![
                                OfficeEditOperation::DocxFormatParagraph {
                                    anchor: a.clone(),
                                    bold: None,
                                    italic: None,
                                    underline: None,
                                    strike: None,
                                    alignment: None,
                                    text_color: color_val.clone(),
                                    highlight_color: None,
                                    font_size_pt: None,
                                    line_spacing_pct: None,
                                    indent_delta: None,
                                    clear_formatting: false,
                                },
                            ]));
                        })
                        .h(px(24.0))
                        .px(px(if is_auto { 6.0 } else { 3.5 }))
                        .rounded(px(6.0))
                        .hover(move |s| s.bg(base.surface_hover))
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .child(chip),
                );
            }

            // 2. Highlight swatches
            let mut hl_row = view().w_full().flex_row().items_center().gap(px(5.0));
            for (hl_opt, swatch_rgb, label) in [
                (None, 0x000000u32, locale.tr("None", "无高亮", "無醒目")),
                (Some("yellow"), 0xFEF08A, "Yellow"),
                (Some("green"), 0xBBF7D0, "Green"),
                (Some("cyan"), 0xA5F3FC, "Cyan"),
                (Some("pink"), 0xFBCFE8, "Pink"),
                (Some("lightGray"), 0xE2E8F0, "Gray"),
            ] {
                let b = Arc::clone(&bridge);
                let a = anchor.clone();
                let hl_val = Some(hl_opt.unwrap_or("none").to_owned());
                let is_none = hl_opt.is_none();
                let chip: AnyElement = if is_none {
                    text(label)
                        .text_size(px(10.5))
                        .text_color(base.fg_secondary)
                        .into_element()
                } else {
                    view()
                        .size(px(16.0))
                        .rounded(px(4.5))
                        .bg(rgb(swatch_rgb))
                        .border_1()
                        .border_color(theme.paper_border)
                        .into_element()
                };
                hl_row = hl_row.child(
                    button()
                        .on_press(move || {
                            dock_popover.set(OfficeDockPopover::None);
                            b.send(OfficeUiCommand::ApplyEdits(vec![
                                OfficeEditOperation::DocxFormatParagraph {
                                    anchor: a.clone(),
                                    bold: None,
                                    italic: None,
                                    underline: None,
                                    strike: None,
                                    alignment: None,
                                    text_color: None,
                                    highlight_color: hl_val.clone(),
                                    font_size_pt: None,
                                    line_spacing_pct: None,
                                    indent_delta: None,
                                    clear_formatting: false,
                                },
                            ]));
                        })
                        .h(px(24.0))
                        .px(px(if is_none { 6.0 } else { 3.5 }))
                        .rounded(px(6.0))
                        .hover(move |s| s.bg(base.surface_hover))
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .child(chip),
                );
            }

            // 3. Font sizes
            let mut size_row = view().w_full().flex_row().items_center().gap(px(4.0));
            for sz in [10u16, 12, 14, 16, 18, 22] {
                let b = Arc::clone(&bridge);
                let a = anchor.clone();
                size_row = size_row.child(pod_text_btn(
                    format!("{sz}"),
                    None,
                    false,
                    snap.busy,
                    theme,
                    move || {
                        dock_popover.set(OfficeDockPopover::None);
                        b.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::DocxFormatParagraph {
                                anchor: a.clone(),
                                bold: None,
                                italic: None,
                                underline: None,
                                strike: None,
                                alignment: None,
                                text_color: None,
                                highlight_color: None,
                                font_size_pt: Some(sz),
                                line_spacing_pct: None,
                                indent_delta: None,
                                clear_formatting: false,
                            },
                        ]));
                    },
                ));
            }

            // 4. Line spacing
            let mut ls_row = view().w_full().flex_row().items_center().gap(px(4.0));
            for (pct, lbl) in [
                (100u16, "1.0×"),
                (115, "1.15×"),
                (150, "1.5×"),
                (200, "2.0×"),
            ] {
                let b = Arc::clone(&bridge);
                let a = anchor.clone();
                ls_row = ls_row.child(pod_text_btn(
                    lbl,
                    None,
                    false,
                    snap.busy,
                    theme,
                    move || {
                        dock_popover.set(OfficeDockPopover::None);
                        b.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::DocxFormatParagraph {
                                anchor: a.clone(),
                                bold: None,
                                italic: None,
                                underline: None,
                                strike: None,
                                alignment: None,
                                text_color: None,
                                highlight_color: None,
                                font_size_pt: None,
                                line_spacing_pct: Some(pct),
                                indent_delta: None,
                                clear_formatting: false,
                            },
                        ]));
                    },
                ));
            }

            // 5. Indent + Clear formatting
            let b_outdent = Arc::clone(&bridge);
            let a_outdent = anchor.clone();
            let b_indent = Arc::clone(&bridge);
            let a_indent = anchor.clone();
            let b_clear = bridge;
            let a_clear = anchor;

            let indent_row = view()
                .w_full()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .child(pod_text_btn(
                    locale.tr("Outdent", "减少缩进", "減少縮排"),
                    None,
                    false,
                    snap.busy,
                    theme,
                    move || {
                        b_outdent.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::DocxFormatParagraph {
                                anchor: a_outdent.clone(),
                                bold: None,
                                italic: None,
                                underline: None,
                                strike: None,
                                alignment: None,
                                text_color: None,
                                highlight_color: None,
                                font_size_pt: None,
                                line_spacing_pct: None,
                                indent_delta: Some(-1),
                                clear_formatting: false,
                            },
                        ]));
                    },
                ))
                .child(pod_text_btn(
                    locale.tr("Indent", "增加缩进", "增加縮排"),
                    None,
                    false,
                    snap.busy,
                    theme,
                    move || {
                        b_indent.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::DocxFormatParagraph {
                                anchor: a_indent.clone(),
                                bold: None,
                                italic: None,
                                underline: None,
                                strike: None,
                                alignment: None,
                                text_color: None,
                                highlight_color: None,
                                font_size_pt: None,
                                line_spacing_pct: None,
                                indent_delta: Some(1),
                                clear_formatting: false,
                            },
                        ]));
                    },
                ));

            card = card
                .child(
                    text(locale.tr("Text color", "文字颜色", "文字色彩"))
                        .text_size(px(10.5))
                        .text_color(base.fg_muted),
                )
                .child(fg_row)
                .child(
                    text(locale.tr("Highlight", "荧光高亮", "螢光醒目"))
                        .text_size(px(10.5))
                        .text_color(base.fg_muted),
                )
                .child(hl_row)
                .child(
                    text(locale.tr("Font size (pt)", "字号 (pt)", "字級 (pt)"))
                        .text_size(px(10.5))
                        .text_color(base.fg_muted),
                )
                .child(size_row)
                .child(
                    text(locale.tr("Line spacing", "段落行距", "段落行距"))
                        .text_size(px(10.5))
                        .text_color(base.fg_muted),
                )
                .child(ls_row)
                .child(indent_row)
                .child(
                    view()
                        .w_full()
                        .h(px(1.0))
                        .my(px(2.0))
                        .bg(base.divider_border),
                )
                .child(popover_item_btn(
                    locale.tr("Clear paragraph formatting", "清除段落格式", "清除段落格式"),
                    theme,
                    move || {
                        dock_popover.set(OfficeDockPopover::None);
                        b_clear.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::DocxFormatParagraph {
                                anchor: a_clear.clone(),
                                bold: None,
                                italic: None,
                                underline: None,
                                strike: None,
                                alignment: None,
                                text_color: None,
                                highlight_color: None,
                                font_size_pt: None,
                                line_spacing_pct: None,
                                indent_delta: None,
                                clear_formatting: true,
                            },
                        ]));
                    },
                ));
            card.into_element()
        }
        OfficeDockPopover::DocxInsertHub => {
            let active_para = active_docx_paragraph_state(snap);
            let anchor = active_para
                .as_ref()
                .map(|p| p.anchor.clone())
                .unwrap_or_else(|| "p0".to_owned());
            let cur_link = active_para
                .as_ref()
                .and_then(|p| p.hyperlink.clone())
                .unwrap_or_default();
            let cur_text = active_para
                .as_ref()
                .map(|p| p.text.clone())
                .unwrap_or_default();

            let b_para = Arc::clone(&bridge);
            let a_para = anchor.clone();
            let b_tbl = Arc::clone(&bridge);
            let a_tbl = anchor.clone();
            let b_pb = Arc::clone(&bridge);
            let a_pb = anchor;

            popover_card_shell(220.0, theme)
                .child(popover_item_btn(
                    locale.tr("New paragraph", "插入新段落", "插入新段落"),
                    theme,
                    move || {
                        let seed = locale.tr("New paragraph text", "新段落内容", "新段落內容");
                        dock_popover.set(OfficeDockPopover::None);
                        b_para.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::DocxInsertParagraph {
                                after_anchor: a_para.clone(),
                                text: seed.to_owned(),
                                style_id: None,
                            },
                        ]));
                    },
                ))
                .child(popover_item_btn(
                    locale.tr("Table (3×3)", "插入表格 (3×3)", "插入表格 (3×3)"),
                    theme,
                    move || {
                        dock_popover.set(OfficeDockPopover::None);
                        b_tbl.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::DocxInsertTable {
                                after_anchor: a_tbl.clone(),
                                rows: 3,
                                cols: 3,
                            },
                        ]));
                    },
                ))
                .child(popover_item_btn(
                    locale.tr("Page break", "插入分页符", "插入分頁符號"),
                    theme,
                    move || {
                        dock_popover.set(OfficeDockPopover::None);
                        b_pb.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::DocxInsertPageBreak {
                                after_anchor: a_pb.clone(),
                            },
                        ]));
                    },
                ))
                .child(
                    view()
                        .w_full()
                        .h(px(1.0))
                        .my(px(2.0))
                        .bg(base.divider_border),
                )
                .child(popover_item_btn(
                    locale.tr("Inline image", "插入本地图片", "插入本機圖片"),
                    theme,
                    move || {
                        dock_popover.set(OfficeDockPopover::DocxInsertImage);
                    },
                ))
                .child(popover_item_btn(
                    locale.tr("Paragraph hyperlink", "段落超链接", "段落超連結"),
                    theme,
                    move || {
                        docx_tools.hyperlink_url_draft.set(cur_link.clone());
                        docx_tools.hyperlink_label_draft.set(cur_text.clone());
                        dock_popover.set(OfficeDockPopover::DocxHyperlink);
                    },
                ))
                .child(popover_item_btn(
                    locale.tr("Footnote / Endnote", "插入脚注或尾注", "插入註腳或章節附註"),
                    theme,
                    move || {
                        docx_tools.footnote_text_draft.set(String::new());
                        dock_popover.set(OfficeDockPopover::DocxFootnote);
                    },
                ))
                .into_element()
        }
        OfficeDockPopover::DocxInsertImage => {
            let anchor = active_docx_paragraph_state(snap)
                .map(|p| p.anchor)
                .unwrap_or_else(|| "p0".to_owned());
            let cur_w = docx_tools.image_width_pt.get();
            let mut width_row = view().w_full().flex_row().items_center().gap(px(4.0));
            for w_pt in [180u16, 260, 340, 440] {
                width_row = width_row.child(pod_text_btn(
                    format!("{w_pt}pt"),
                    None,
                    cur_w == w_pt,
                    snap.busy,
                    theme,
                    move || docx_tools.image_width_pt.set(w_pt),
                ));
            }
            let b_ins = bridge;
            let a_ins = anchor;
            popover_card_shell(296.0, theme)
                .child(
                    text(locale.tr(
                        "Insert inline image from workspace",
                        "从工作区插入内联图片",
                        "從工作區插入內嵌圖片",
                    ))
                    .text_size(px(11.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(base.fg),
                )
                .child(
                    view()
                        .w_full()
                        .h(px(28.0))
                        .px(px(8.0))
                        .rounded(px(7.0))
                        .bg(base.field_bg(false))
                        .border_1()
                        .border_color(base.input_border)
                        .flex_row()
                        .items_center()
                        .child(
                            input()
                                .value(move || docx_tools.image_path_draft.get())
                                .placeholder(locale.tr(
                                    "Workspace path (e.g. assets/chart.png)",
                                    "工作区图片路径（如 assets/chart.png）",
                                    "工作區圖片路徑（如 assets/chart.png）",
                                ))
                                .placeholder_color(base.fg_muted)
                                .caret_color(base.primary)
                                .text_size(px(11.5))
                                .text_color(base.fg)
                                .auto_focus(true)
                                .w_full()
                                .on_change(move |v: &str| {
                                    docx_tools.image_path_draft.set(v.to_owned())
                                })
                                .on_key_press(move |k: &str| {
                                    if k == "Escape" {
                                        dock_popover.set(OfficeDockPopover::None);
                                    }
                                }),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .h(px(26.0))
                        .px(px(8.0))
                        .rounded(px(7.0))
                        .bg(base.field_bg(false))
                        .border_1()
                        .border_color(base.input_border)
                        .flex_row()
                        .items_center()
                        .child(
                            input()
                                .value(move || docx_tools.image_alt_draft.get())
                                .placeholder(locale.tr(
                                    "Alt text (optional)",
                                    "图片说明（可选）",
                                    "圖片說明（選填）",
                                ))
                                .placeholder_color(base.fg_muted)
                                .caret_color(base.primary)
                                .text_size(px(11.5))
                                .text_color(base.fg)
                                .w_full()
                                .on_change(move |v: &str| {
                                    docx_tools.image_alt_draft.set(v.to_owned())
                                }),
                        ),
                )
                .child(
                    text(locale.tr("Initial width", "初始宽度", "初始寬度"))
                        .text_size(px(10.5))
                        .text_color(base.fg_muted),
                )
                .child(width_row)
                .child(
                    view()
                        .w_full()
                        .pt(px(4.0))
                        .flex_row()
                        .justify_end()
                        .gap(px(6.0))
                        .child(pod_text_btn(
                            locale.tr("Cancel", "取消", "取消"),
                            None,
                            false,
                            false,
                            theme,
                            move || dock_popover.set(OfficeDockPopover::None),
                        ))
                        .child(
                            button()
                                .on_press(move || {
                                    let path_val = docx_tools
                                        .image_path_draft
                                        .get_untracked()
                                        .trim()
                                        .to_owned();
                                    if path_val.is_empty() {
                                        return;
                                    }
                                    let alt_raw = docx_tools
                                        .image_alt_draft
                                        .get_untracked()
                                        .trim()
                                        .to_owned();
                                    let w_pt = docx_tools.image_width_pt.get_untracked();
                                    dock_popover.set(OfficeDockPopover::None);
                                    b_ins.send(OfficeUiCommand::ApplyEdits(vec![
                                        OfficeEditOperation::DocxInsertImage {
                                            after_anchor: a_ins.clone(),
                                            image_path: Some(path_val),
                                            data_base64: None,
                                            mime_type: None,
                                            width_pt: Some(w_pt),
                                            height_pt: None,
                                            alt_text: (!alt_raw.is_empty()).then_some(alt_raw),
                                        },
                                    ]));
                                })
                                .h(px(26.0))
                                .px(px(11.0))
                                .rounded(px(7.0))
                                .bg(base.primary)
                                .flex_row()
                                .items_center()
                                .child(
                                    text(locale.tr("Insert image", "插入图片", "插入圖片"))
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(base.primary_fg),
                                ),
                        ),
                )
                .into_element()
        }
        OfficeDockPopover::DocxHyperlink => {
            let anchor = active_docx_paragraph_state(snap)
                .map(|p| p.anchor)
                .unwrap_or_else(|| "p0".to_owned());
            let b_apply = Arc::clone(&bridge);
            let a_apply = anchor.clone();
            let b_remove = bridge;
            let a_remove = anchor;

            popover_card_shell(296.0, theme)
                .child(
                    text(locale.tr("Paragraph hyperlink", "段落超链接", "段落超連結"))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(base.fg),
                )
                .child(
                    view()
                        .w_full()
                        .h(px(28.0))
                        .px(px(8.0))
                        .rounded(px(7.0))
                        .bg(base.field_bg(false))
                        .border_1()
                        .border_color(base.input_border)
                        .flex_row()
                        .items_center()
                        .child(
                            input()
                                .value(move || docx_tools.hyperlink_url_draft.get())
                                .placeholder(locale.tr(
                                    "https://example.com or #bookmark",
                                    "https://example.com 或 #书签",
                                    "https://example.com 或 #書籤",
                                ))
                                .placeholder_color(base.fg_muted)
                                .caret_color(base.primary)
                                .text_size(px(11.5))
                                .text_color(base.fg)
                                .auto_focus(true)
                                .w_full()
                                .on_change(move |v: &str| {
                                    docx_tools.hyperlink_url_draft.set(v.to_owned())
                                })
                                .on_key_press(move |k: &str| {
                                    if k == "Escape" {
                                        dock_popover.set(OfficeDockPopover::None);
                                    }
                                }),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .h(px(26.0))
                        .px(px(8.0))
                        .rounded(px(7.0))
                        .bg(base.field_bg(false))
                        .border_1()
                        .border_color(base.input_border)
                        .flex_row()
                        .items_center()
                        .child(
                            input()
                                .value(move || docx_tools.hyperlink_label_draft.get())
                                .placeholder(locale.tr(
                                    "Display text (optional)",
                                    "显示文字（留空保持原文本）",
                                    "顯示文字（留空維持原文字）",
                                ))
                                .placeholder_color(base.fg_muted)
                                .caret_color(base.primary)
                                .text_size(px(11.5))
                                .text_color(base.fg)
                                .w_full()
                                .on_change(move |v: &str| {
                                    docx_tools.hyperlink_label_draft.set(v.to_owned())
                                }),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .pt(px(4.0))
                        .flex_row()
                        .justify_between()
                        .gap(px(6.0))
                        .child(pod_text_btn(
                            locale.tr("Remove link", "移除链接", "移除連結"),
                            None,
                            false,
                            snap.busy,
                            theme,
                            move || {
                                dock_popover.set(OfficeDockPopover::None);
                                b_remove.send(OfficeUiCommand::ApplyEdits(vec![
                                    OfficeEditOperation::DocxSetParagraphHyperlink {
                                        anchor: a_remove.clone(),
                                        url: None,
                                        display_text: None,
                                    },
                                ]));
                            },
                        ))
                        .child(
                            button()
                                .on_press(move || {
                                    let url_val = docx_tools
                                        .hyperlink_url_draft
                                        .get_untracked()
                                        .trim()
                                        .to_owned();
                                    let lbl_val = docx_tools
                                        .hyperlink_label_draft
                                        .get_untracked()
                                        .trim()
                                        .to_owned();
                                    dock_popover.set(OfficeDockPopover::None);
                                    b_apply.send(OfficeUiCommand::ApplyEdits(vec![
                                        OfficeEditOperation::DocxSetParagraphHyperlink {
                                            anchor: a_apply.clone(),
                                            url: (!url_val.is_empty()).then_some(url_val),
                                            display_text: (!lbl_val.is_empty()).then_some(lbl_val),
                                        },
                                    ]));
                                })
                                .h(px(26.0))
                                .px(px(11.0))
                                .rounded(px(7.0))
                                .bg(base.primary)
                                .flex_row()
                                .items_center()
                                .child(
                                    text(locale.tr("Apply link", "应用链接", "套用連結"))
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(base.primary_fg),
                                ),
                        ),
                )
                .into_element()
        }
        OfficeDockPopover::DocxFootnote => {
            let anchor = active_docx_paragraph_state(snap)
                .map(|p| p.anchor)
                .unwrap_or_else(|| "p0".to_owned());
            let is_endnote = docx_tools.footnote_is_endnote.get();
            let b_add = bridge;
            let a_add = anchor;

            popover_card_shell(296.0, theme)
                .child(
                    text(locale.tr(
                        "Insert Footnote / Endnote",
                        "插入脚注或尾注",
                        "插入註腳或章節附註",
                    ))
                    .text_size(px(11.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(base.fg),
                )
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .child(pod_text_btn(
                            locale.tr("Footnote", "脚注 (页底)", "註腳 (頁底)"),
                            None,
                            !is_endnote,
                            false,
                            theme,
                            move || docx_tools.footnote_is_endnote.set(false),
                        ))
                        .child(pod_text_btn(
                            locale.tr("Endnote", "尾注 (文末)", "章節附註 (文末)"),
                            None,
                            is_endnote,
                            false,
                            theme,
                            move || docx_tools.footnote_is_endnote.set(true),
                        )),
                )
                .child(
                    view()
                        .w_full()
                        .p(px(7.0))
                        .rounded(px(7.0))
                        .bg(base.field_bg(false))
                        .border_1()
                        .border_color(base.input_border)
                        .child(
                            input()
                                .multiline(true)
                                .value(move || docx_tools.footnote_text_draft.get())
                                .placeholder(locale.tr(
                                    "Enter citation or explanation",
                                    "输入脚注或尾注说明文字",
                                    "輸入註腳或章節附註說明文字",
                                ))
                                .placeholder_color(base.fg_muted)
                                .caret_color(base.primary)
                                .text_size(px(11.5))
                                .text_color(base.fg)
                                .auto_focus(true)
                                .w_full()
                                .on_change(move |v: &str| {
                                    docx_tools.footnote_text_draft.set(v.to_owned())
                                })
                                .on_key_press(move |k: &str| {
                                    if k == "Escape" {
                                        dock_popover.set(OfficeDockPopover::None);
                                    }
                                }),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .pt(px(4.0))
                        .flex_row()
                        .justify_end()
                        .gap(px(6.0))
                        .child(pod_text_btn(
                            locale.tr("Cancel", "取消", "取消"),
                            None,
                            false,
                            false,
                            theme,
                            move || dock_popover.set(OfficeDockPopover::None),
                        ))
                        .child(
                            button()
                                .on_press(move || {
                                    let body = docx_tools
                                        .footnote_text_draft
                                        .get_untracked()
                                        .trim()
                                        .to_owned();
                                    if body.is_empty() {
                                        return;
                                    }
                                    let endnote_flag =
                                        docx_tools.footnote_is_endnote.get_untracked();
                                    dock_popover.set(OfficeDockPopover::None);
                                    b_add.send(OfficeUiCommand::ApplyEdits(vec![
                                        OfficeEditOperation::DocxAddFootnote {
                                            anchor: a_add.clone(),
                                            text: body,
                                            is_endnote: endnote_flag,
                                        },
                                    ]));
                                })
                                .h(px(26.0))
                                .px(px(11.0))
                                .rounded(px(7.0))
                                .bg(base.primary)
                                .flex_row()
                                .items_center()
                                .child(
                                    text(locale.tr("Insert note", "插入注释", "插入附註"))
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(base.primary_fg),
                                ),
                        ),
                )
                .into_element()
        }
        OfficeDockPopover::DocxPageSetup => {
            let (cur_orient, cur_size, cur_margin) = snap
                .document
                .as_ref()
                .and_then(|d| match &d.summary {
                    OfficeFormatSummary::Docx(s) => Some((
                        s.page_orientation
                            .clone()
                            .unwrap_or_else(|| "portrait".to_owned()),
                        s.page_size_name.clone().unwrap_or_else(|| "A4".to_owned()),
                        s.margin_preset
                            .clone()
                            .unwrap_or_else(|| "normal".to_owned()),
                    )),
                    _ => None,
                })
                .unwrap_or_else(|| ("portrait".to_owned(), "A4".to_owned(), "normal".to_owned()));

            let mut orient_row = view().w_full().flex_row().items_center().gap(px(4.0));
            for (val, lbl) in [
                ("portrait", locale.tr("Portrait", "纵向", "縱向")),
                ("landscape", locale.tr("Landscape", "横向", "橫向")),
            ] {
                let b = Arc::clone(&bridge);
                let v = val.to_owned();
                orient_row = orient_row.child(pod_text_btn(
                    lbl,
                    None,
                    cur_orient.eq_ignore_ascii_case(val),
                    snap.busy,
                    theme,
                    move || {
                        b.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::DocxSetPageSetup {
                                orientation: Some(v.clone()),
                                page_size: None,
                                margin_preset: None,
                                margin_top_pt: None,
                                margin_bottom_pt: None,
                                margin_left_pt: None,
                                margin_right_pt: None,
                            },
                        ]));
                    },
                ));
            }
            for sz in ["A4", "Letter"] {
                let b = Arc::clone(&bridge);
                let v = sz.to_owned();
                orient_row = orient_row.child(pod_text_btn(
                    sz,
                    None,
                    cur_size.eq_ignore_ascii_case(sz),
                    snap.busy,
                    theme,
                    move || {
                        b.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::DocxSetPageSetup {
                                orientation: None,
                                page_size: Some(v.clone()),
                                margin_preset: None,
                                margin_top_pt: None,
                                margin_bottom_pt: None,
                                margin_left_pt: None,
                                margin_right_pt: None,
                            },
                        ]));
                    },
                ));
            }

            let mut margin_row = view().w_full().flex_row().items_center().gap(px(4.0));
            for (val, lbl) in [
                ("normal", locale.tr("Normal", "标准", "標準")),
                ("narrow", locale.tr("Narrow", "窄边距", "窄邊距")),
                ("wide", locale.tr("Wide", "宽边距", "寬邊距")),
            ] {
                let b = Arc::clone(&bridge);
                let v = val.to_owned();
                margin_row = margin_row.child(pod_text_btn(
                    lbl,
                    None,
                    cur_margin.eq_ignore_ascii_case(val),
                    snap.busy,
                    theme,
                    move || {
                        b.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::DocxSetPageSetup {
                                orientation: None,
                                page_size: None,
                                margin_preset: Some(v.clone()),
                                margin_top_pt: None,
                                margin_bottom_pt: None,
                                margin_left_pt: None,
                                margin_right_pt: None,
                            },
                        ]));
                    },
                ));
            }

            let pnum_on = docx_tools.footer_page_numbers.get();
            let b_hf = bridge;
            popover_card_shell(300.0, theme)
                .child(
                    text(locale.tr(
                        "Page Orientation & Paper Size",
                        "纸张方向与尺寸",
                        "紙張方向與尺寸",
                    ))
                    .text_size(px(10.5))
                    .text_color(base.fg_muted),
                )
                .child(orient_row)
                .child(
                    text(locale.tr("Margins", "页边距", "邊界"))
                        .text_size(px(10.5))
                        .text_color(base.fg_muted),
                )
                .child(margin_row)
                .child(
                    view()
                        .w_full()
                        .h(px(1.0))
                        .my(px(2.0))
                        .bg(base.divider_border),
                )
                .child(
                    text(locale.tr(
                        "Header, Footer & Page Numbers",
                        "页眉、页脚与页码",
                        "頁首、頁尾與頁碼",
                    ))
                    .text_size(px(10.5))
                    .text_color(base.fg_muted),
                )
                .child(
                    view()
                        .w_full()
                        .h(px(26.0))
                        .px(px(8.0))
                        .rounded(px(7.0))
                        .bg(base.field_bg(false))
                        .border_1()
                        .border_color(base.input_border)
                        .flex_row()
                        .items_center()
                        .child(
                            input()
                                .value(move || docx_tools.header_text_draft.get())
                                .placeholder(locale.tr("Header text", "页眉文字", "頁首文字"))
                                .placeholder_color(base.fg_muted)
                                .caret_color(base.primary)
                                .text_size(px(11.5))
                                .text_color(base.fg)
                                .w_full()
                                .on_change(move |v: &str| {
                                    docx_tools.header_text_draft.set(v.to_owned())
                                }),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .h(px(26.0))
                        .px(px(8.0))
                        .rounded(px(7.0))
                        .bg(base.field_bg(false))
                        .border_1()
                        .border_color(base.input_border)
                        .flex_row()
                        .items_center()
                        .child(
                            input()
                                .value(move || docx_tools.footer_text_draft.get())
                                .placeholder(locale.tr("Footer text", "页脚文字", "頁尾文字"))
                                .placeholder_color(base.fg_muted)
                                .caret_color(base.primary)
                                .text_size(px(11.5))
                                .text_color(base.fg)
                                .w_full()
                                .on_change(move |v: &str| {
                                    docx_tools.footer_text_draft.set(v.to_owned())
                                }),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .pt(px(2.0))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(pod_text_btn(
                            locale.tr("Page numbers", "页脚页码", "頁尾頁碼"),
                            Some(icons::check()),
                            pnum_on,
                            false,
                            theme,
                            move || docx_tools.footer_page_numbers.set(!pnum_on),
                        ))
                        .child(
                            button()
                                .on_press(move || {
                                    let hdr = docx_tools.header_text_draft.get_untracked();
                                    let ftr = docx_tools.footer_text_draft.get_untracked();
                                    let pnum = docx_tools.footer_page_numbers.get_untracked();
                                    dock_popover.set(OfficeDockPopover::None);
                                    b_hf.send(OfficeUiCommand::ApplyEdits(vec![
                                        OfficeEditOperation::DocxSetHeaderFooter {
                                            header_text: Some(hdr),
                                            footer_text: Some(ftr),
                                            include_page_numbers: Some(pnum),
                                        },
                                    ]));
                                })
                                .h(px(26.0))
                                .px(px(11.0))
                                .rounded(px(7.0))
                                .bg(base.primary)
                                .flex_row()
                                .items_center()
                                .child(
                                    text(locale.tr(
                                        "Save header/footer",
                                        "保存页眉页脚",
                                        "儲存頁首頁尾",
                                    ))
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(base.primary_fg),
                                ),
                        ),
                )
                .into_element()
        }
        OfficeDockPopover::DocxTableStyle => {
            let (table_anchor, row_idx, col_idx) = docx_tools
                .table_style_target
                .get()
                .unwrap_or_else(|| ("table:0".to_owned(), 0, 0));
            let scope_now = docx_tools.table_style_scope.get();
            let mut scope_row = view().w_full().flex_row().items_center().gap(px(4.0));
            for (sc, lbl) in [
                ("cell", locale.tr("Cell", "当前格", "目前格")),
                ("row", locale.tr("Row", "整行", "整列")),
                ("table", locale.tr("Table", "整表", "整表")),
            ] {
                scope_row = scope_row.child(pod_text_btn(
                    lbl,
                    None,
                    scope_now.as_ref() == sc,
                    false,
                    theme,
                    move || docx_tools.table_style_scope.set(SharedString::from(sc)),
                ));
            }

            let mut fill_row = view().w_full().flex_row().items_center().gap(px(5.0));
            for (hex_opt, swatch_rgb, lbl) in [
                (None, 0x000000u32, locale.tr("None", "无底色", "無底色")),
                (Some("#FEF3C7"), 0xFEF3C7, "Amber"),
                (Some("#DBEAFE"), 0xDBEAFE, "Blue"),
                (Some("#DCFCE7"), 0xDCFCE7, "Green"),
                (Some("#FFE4E6"), 0xFFE4E6, "Rose"),
                (Some("#F3E8FF"), 0xF3E8FF, "Violet"),
                (Some("#E2E8F0"), 0xE2E8F0, "Slate"),
            ] {
                let b = Arc::clone(&bridge);
                let ta = table_anchor.clone();
                let is_none = hex_opt.is_none();
                let fill_val = Some(hex_opt.unwrap_or("none").to_owned());
                let chip: AnyElement = if is_none {
                    text(lbl)
                        .text_size(px(10.5))
                        .text_color(base.fg_secondary)
                        .into_element()
                } else {
                    view()
                        .size(px(16.0))
                        .rounded(px(4.5))
                        .bg(rgb(swatch_rgb))
                        .border_1()
                        .border_color(theme.paper_border)
                        .into_element()
                };
                fill_row = fill_row.child(
                    button()
                        .on_press(move || {
                            let sc = docx_tools.table_style_scope.get_untracked().to_string();
                            dock_popover.set(OfficeDockPopover::None);
                            b.send(OfficeUiCommand::ApplyEdits(vec![
                                OfficeEditOperation::DocxStyleTableCell {
                                    table_anchor: ta.clone(),
                                    row_index: row_idx,
                                    col_index: col_idx,
                                    fill_color: fill_val.clone(),
                                    border_preset: None,
                                    border_color: None,
                                    scope: Some(sc),
                                },
                            ]));
                        })
                        .h(px(24.0))
                        .px(px(if is_none { 6.0 } else { 3.5 }))
                        .rounded(px(6.0))
                        .hover(move |s| s.bg(base.surface_hover))
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .child(chip),
                );
            }

            let mut border_row = view().w_full().flex_row().items_center().gap(px(4.0));
            for (preset, lbl) in [
                ("all", locale.tr("All", "全框线", "全框線")),
                ("outer", locale.tr("Outer", "仅外框", "僅外框")),
                ("bottom", locale.tr("Bottom", "仅底线", "僅底線")),
                ("none", locale.tr("None", "无框线", "無框線")),
            ] {
                let b = Arc::clone(&bridge);
                let ta = table_anchor.clone();
                let pr = preset.to_owned();
                border_row = border_row.child(pod_text_btn(
                    lbl,
                    None,
                    false,
                    snap.busy,
                    theme,
                    move || {
                        let sc = docx_tools.table_style_scope.get_untracked().to_string();
                        dock_popover.set(OfficeDockPopover::None);
                        b.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::DocxStyleTableCell {
                                table_anchor: ta.clone(),
                                row_index: row_idx,
                                col_index: col_idx,
                                fill_color: None,
                                border_preset: Some(pr.clone()),
                                border_color: None,
                                scope: Some(sc),
                            },
                        ]));
                    },
                ));
            }

            popover_card_shell(276.0, theme)
                .child(
                    text(locale.tr("Apply to", "应用范围", "套用範圍"))
                        .text_size(px(10.5))
                        .text_color(base.fg_muted),
                )
                .child(scope_row)
                .child(
                    text(locale.tr("Cell shading", "单元格底色", "儲存格底色"))
                        .text_size(px(10.5))
                        .text_color(base.fg_muted),
                )
                .child(fill_row)
                .child(
                    text(locale.tr("Borders", "边框预设", "框線預設"))
                        .text_size(px(10.5))
                        .text_color(base.fg_muted),
                )
                .child(border_row)
                .into_element()
        }
        OfficeDockPopover::XlsxFillColor => {
            let mut card = popover_card_shell(272.0, theme);

            // 1. Fill swatches
            let mut fill_row = view().w_full().flex_row().items_center().gap(px(5.0));
            for (hex_opt, swatch_rgb, label) in [
                (None, 0x000000u32, locale.tr("None", "无底色", "無底色")),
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
                        .text_size(px(10.5))
                        .text_color(base.fg_secondary)
                        .into_element()
                } else {
                    view()
                        .size(px(16.0))
                        .rounded(px(4.5))
                        .bg(rgb(swatch_rgb))
                        .border_1()
                        .border_color(theme.paper_border)
                        .into_element()
                };
                fill_row = fill_row.child(
                    button()
                        .on_press(move || {
                            dock_popover.set(OfficeDockPopover::None);
                            b.send(OfficeUiCommand::ApplyEdits(vec![
                                OfficeEditOperation::XlsxPatchRangeStyle {
                                    sheet_index: sheet_idx,
                                    range_a1: r.clone(),
                                    bold: None,
                                    italic: None,
                                    underline: None,
                                    strikethrough: None,
                                    font_size_pt: None,
                                    text_color: None,
                                    fill_color: fill.clone(),
                                    border_preset: None,
                                    horizontal_align: None,
                                    vertical_align: None,
                                    wrap_text: None,
                                    clear_formatting: false,
                                },
                            ]));
                        })
                        .h(px(24.0))
                        .px(px(if clear { 6.0 } else { 3.5 }))
                        .rounded(px(6.0))
                        .hover(move |s| s.bg(base.surface_hover))
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .child(swatch),
                );
            }

            // 2. Text color swatches
            let mut fg_row = view().w_full().flex_row().items_center().gap(px(5.0));
            for (hex_opt, swatch_rgb, label) in [
                (None, 0x000000u32, locale.tr("Auto", "默认", "預設")),
                (Some("#0F172A"), 0x0F172A, "Ink"),
                (Some("#DC2626"), 0xDC2626, "Red"),
                (Some("#D97706"), 0xD97706, "Amber"),
                (Some("#15803D"), 0x15803D, "Green"),
                (Some("#2563EB"), 0x2563EB, "Blue"),
                (Some("#7C3AED"), 0x7C3AED, "Violet"),
            ] {
                let b = Arc::clone(&bridge);
                let r = range_a1.clone();
                let is_auto = hex_opt.is_none();
                let color_val = Some(hex_opt.unwrap_or("none").to_owned());
                let swatch: AnyElement = if is_auto {
                    text(label)
                        .text_size(px(10.5))
                        .text_color(base.fg_secondary)
                        .into_element()
                } else {
                    view()
                        .size(px(16.0))
                        .rounded(px(4.5))
                        .bg(rgb(swatch_rgb))
                        .border_1()
                        .border_color(theme.paper_border)
                        .into_element()
                };
                fg_row = fg_row.child(
                    button()
                        .on_press(move || {
                            dock_popover.set(OfficeDockPopover::None);
                            b.send(OfficeUiCommand::ApplyEdits(vec![
                                OfficeEditOperation::XlsxPatchRangeStyle {
                                    sheet_index: sheet_idx,
                                    range_a1: r.clone(),
                                    bold: None,
                                    italic: None,
                                    underline: None,
                                    strikethrough: None,
                                    font_size_pt: None,
                                    text_color: color_val.clone(),
                                    fill_color: None,
                                    border_preset: None,
                                    horizontal_align: None,
                                    vertical_align: None,
                                    wrap_text: None,
                                    clear_formatting: false,
                                },
                            ]));
                        })
                        .h(px(24.0))
                        .px(px(if is_auto { 6.0 } else { 3.5 }))
                        .rounded(px(6.0))
                        .hover(move |s| s.bg(base.surface_hover))
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .child(swatch),
                );
            }

            // 3. Font sizes
            let mut size_row = view().w_full().flex_row().items_center().gap(px(4.0));
            for sz in [10u16, 11, 12, 14, 16, 20] {
                let b = Arc::clone(&bridge);
                let r = range_a1.clone();
                size_row = size_row.child(pod_text_btn(
                    format!("{sz}"),
                    None,
                    false,
                    snap.busy,
                    theme,
                    move || {
                        dock_popover.set(OfficeDockPopover::None);
                        b.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::XlsxPatchRangeStyle {
                                sheet_index: sheet_idx,
                                range_a1: r.clone(),
                                bold: None,
                                italic: None,
                                underline: None,
                                strikethrough: None,
                                font_size_pt: Some(sz),
                                text_color: None,
                                fill_color: None,
                                border_preset: None,
                                horizontal_align: None,
                                vertical_align: None,
                                wrap_text: None,
                                clear_formatting: false,
                            },
                        ]));
                    },
                ));
            }

            // 4. Vertical alignment
            let mut valign_row = view().w_full().flex_row().items_center().gap(px(4.0));
            for (v_key, v_lbl) in [
                ("top", locale.tr("Top", "顶部对齐", "頂部對齊")),
                ("center", locale.tr("Middle", "垂直居中", "垂直置中")),
                ("bottom", locale.tr("Bottom", "底部对齐", "底部對齊")),
            ] {
                let b = Arc::clone(&bridge);
                let r = range_a1.clone();
                let vk = v_key.to_owned();
                valign_row = valign_row.child(pod_text_btn(
                    v_lbl,
                    None,
                    false,
                    snap.busy,
                    theme,
                    move || {
                        dock_popover.set(OfficeDockPopover::None);
                        b.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::XlsxPatchRangeStyle {
                                sheet_index: sheet_idx,
                                range_a1: r.clone(),
                                bold: None,
                                italic: None,
                                underline: None,
                                strikethrough: None,
                                font_size_pt: None,
                                text_color: None,
                                fill_color: None,
                                border_preset: None,
                                horizontal_align: None,
                                vertical_align: Some(vk.clone()),
                                wrap_text: None,
                                clear_formatting: false,
                            },
                        ]));
                    },
                ));
            }

            // 5. Fine-grained border presets
            let mut border_row = view().w_full().flex_row().flex_wrap().gap(px(4.0));
            for (preset, lbl) in [
                ("all", locale.tr("All", "全部", "全部")),
                ("outer", locale.tr("Outer", "外框", "外框")),
                ("bottom", locale.tr("Bottom", "底边", "底邊")),
                ("double_bottom", locale.tr("Double", "双底线", "雙底線")),
                ("dashed_all", locale.tr("Dashed", "虚线", "虛線")),
                ("none", locale.tr("None", "无框线", "無框線")),
            ] {
                let b = Arc::clone(&bridge);
                let r = range_a1.clone();
                let p = preset.to_owned();
                border_row = border_row.child(pod_text_btn(
                    lbl,
                    None,
                    false,
                    snap.busy,
                    theme,
                    move || {
                        dock_popover.set(OfficeDockPopover::None);
                        b.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::XlsxPatchRangeStyle {
                                sheet_index: sheet_idx,
                                range_a1: r.clone(),
                                bold: None,
                                italic: None,
                                underline: None,
                                strikethrough: None,
                                font_size_pt: None,
                                text_color: None,
                                fill_color: None,
                                border_preset: Some(p.clone()),
                                horizontal_align: None,
                                vertical_align: None,
                                wrap_text: None,
                                clear_formatting: false,
                            },
                        ]));
                    },
                ));
            }

            let b_clear = bridge;
            let r_clear = range_a1;

            card = card
                .child(
                    text(locale.tr("Cell fill", "填充底色", "填滿底色"))
                        .text_size(px(10.5))
                        .text_color(base.fg_muted),
                )
                .child(fill_row)
                .child(
                    text(locale.tr("Text color", "文字颜色", "文字色彩"))
                        .text_size(px(10.5))
                        .text_color(base.fg_muted),
                )
                .child(fg_row)
                .child(
                    text(locale.tr("Font size (pt)", "字号 (pt)", "字級 (pt)"))
                        .text_size(px(10.5))
                        .text_color(base.fg_muted),
                )
                .child(size_row)
                .child(
                    text(locale.tr("Vertical align", "垂直对齐", "垂直對齊"))
                        .text_size(px(10.5))
                        .text_color(base.fg_muted),
                )
                .child(valign_row)
                .child(
                    text(locale.tr("Borders", "边框预设", "框線預設"))
                        .text_size(px(10.5))
                        .text_color(base.fg_muted),
                )
                .child(border_row)
                .child(
                    view()
                        .w_full()
                        .h(px(1.0))
                        .my(px(2.0))
                        .bg(base.divider_border),
                )
                .child(popover_item_btn(
                    locale.tr("Clear range formatting", "清除选区格式", "清除選區格式"),
                    theme,
                    move || {
                        dock_popover.set(OfficeDockPopover::None);
                        b_clear.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::XlsxPatchRangeStyle {
                                sheet_index: sheet_idx,
                                range_a1: r_clear.clone(),
                                bold: None,
                                italic: None,
                                underline: None,
                                strikethrough: None,
                                font_size_pt: None,
                                text_color: None,
                                fill_color: None,
                                border_preset: None,
                                horizontal_align: None,
                                vertical_align: None,
                                wrap_text: None,
                                clear_formatting: true,
                            },
                        ]));
                    },
                ));
            card.into_element()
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
        OfficeDockPopover::XlsxColumnFilter => render_xlsx_column_filter_popover(
            snap,
            sheet_idx,
            dock_popover,
            filter_state,
            theme,
            bridge,
        ),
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
            let hidden_rows_cnt = snap
                .xlsx_viewport
                .as_ref()
                .map_or(0, |v| v.hidden_rows.len());
            let hidden_cols_cnt = snap
                .xlsx_viewport
                .as_ref()
                .map_or(0, |v| v.hidden_cols.len());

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
            let b_hide_row = Arc::clone(&bridge);
            let r_hide_row = range_a1.clone();
            let b_unhide_row = Arc::clone(&bridge);
            let r_unhide_row = range_a1.clone();
            let b_col = Arc::clone(&bridge);
            let r_col = range_a1.clone();
            let b_del_col = Arc::clone(&bridge);
            let r_del_col = range_a1.clone();
            let b_hide_col = Arc::clone(&bridge);
            let r_hide_col = range_a1.clone();
            let b_unhide_col = Arc::clone(&bridge);
            let r_unhide_col = range_a1.clone();
            let b_autofit = Arc::clone(&bridge);
            let r_autofit = range_a1.clone();
            let b_autofit_rows = Arc::clone(&bridge);
            let r_autofit_rows = range_a1.clone();
            let b_row_h_28 = Arc::clone(&bridge);
            let r_row_h_28 = range_a1.clone();
            let b_row_h_40 = Arc::clone(&bridge);
            let r_row_h_40 = range_a1.clone();
            let b_row_h_reset = Arc::clone(&bridge);
            let r_row_h_reset = range_a1.clone();
            let b_dedup = Arc::clone(&bridge);
            let r_dedup = if range_a1.contains(':') {
                range_a1.clone()
            } else if let Some(vp) = snap.xlsx_viewport.as_ref() {
                let last_col =
                    crate::xlsx_grid::col_index_to_letters(vp.total_cols.saturating_sub(1));
                let last_row = vp.total_rows.max(2);
                format!("A1:{last_col}{last_row}")
            } else {
                range_a1.clone()
            };
            let b_paste_val = Arc::clone(&bridge);
            let b_paste_trans = Arc::clone(&bridge);
            let sel_anchor_for_paste = snap.selection.as_ref().map(|s| s.anchor.clone());
            let sel_anchor_for_trans = sel_anchor_for_paste.clone();
            let active_cell_link = active_xlsx_cell_state(snap).and_then(|c| c.hyperlink.clone());
            let active_cell_disp = active_xlsx_cell_state(snap)
                .map(|c| c.display_value.clone())
                .unwrap_or_default();
            let active_cell_comment = active_xlsx_cell_state(snap)
                .and_then(|c| c.comment.clone())
                .unwrap_or_default();
            let active_cell_validation = active_xlsx_cell_state(snap)
                .and_then(|c| c.validation_options.as_ref())
                .map(|opts| opts.join(", "))
                .unwrap_or_default();
            let b_clr = Arc::clone(&bridge);
            let r_clr = range_a1;

            let mut list = view()
                .w_full()
                .flex_col()
                .gap(px(2.0))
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
                .child(
                    view()
                        .w_full()
                        .h(px(1.0))
                        .my(px(2.0))
                        .bg(base.divider_border),
                )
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
                    locale.tr("Hide selected rows", "隐藏所选行", "隱藏所選列"),
                    theme,
                    move || {
                        dock_popover.set(OfficeDockPopover::None);
                        b_hide_row.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::XlsxSetRowsHidden {
                                sheet_index: sheet_idx,
                                range_a1: Some(r_hide_row.clone()),
                                hidden: true,
                            },
                        ]));
                    },
                ))
                .child(popover_item_btn(
                    locale.tr("Unhide selected rows", "取消隐藏所选行", "取消隱藏所選列"),
                    theme,
                    move || {
                        dock_popover.set(OfficeDockPopover::None);
                        b_unhide_row.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::XlsxSetRowsHidden {
                                sheet_index: sheet_idx,
                                range_a1: Some(r_unhide_row.clone()),
                                hidden: false,
                            },
                        ]));
                    },
                ));

            if hidden_rows_cnt > 0 {
                let b_unhide_all_rows = Arc::clone(&bridge);
                let lbl = locale.tr_fmt(
                    "Unhide all rows ({n})",
                    "取消隐藏全部行 ({n})",
                    "取消隱藏全部列 ({n})",
                    &[("n", hidden_rows_cnt.to_string())],
                );
                list = list.child(popover_item_btn(&lbl, theme, move || {
                    dock_popover.set(OfficeDockPopover::None);
                    b_unhide_all_rows.send(OfficeUiCommand::ApplyEdits(vec![
                        OfficeEditOperation::XlsxSetRowsHidden {
                            sheet_index: sheet_idx,
                            range_a1: None,
                            hidden: false,
                        },
                    ]));
                }));
            }

            list = list
                .child(
                    view()
                        .w_full()
                        .h(px(1.0))
                        .my(px(2.0))
                        .bg(base.divider_border),
                )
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
                    locale.tr("Hide selected columns", "隐藏所选列", "隱藏所選欄"),
                    theme,
                    move || {
                        dock_popover.set(OfficeDockPopover::None);
                        b_hide_col.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::XlsxSetColumnsHidden {
                                sheet_index: sheet_idx,
                                range_a1: Some(r_hide_col.clone()),
                                hidden: true,
                            },
                        ]));
                    },
                ))
                .child(popover_item_btn(
                    locale.tr(
                        "Unhide selected columns",
                        "取消隐藏所选列",
                        "取消隱藏所選欄",
                    ),
                    theme,
                    move || {
                        dock_popover.set(OfficeDockPopover::None);
                        b_unhide_col.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::XlsxSetColumnsHidden {
                                sheet_index: sheet_idx,
                                range_a1: Some(r_unhide_col.clone()),
                                hidden: false,
                            },
                        ]));
                    },
                ));

            if hidden_cols_cnt > 0 {
                let b_unhide_all_cols = Arc::clone(&bridge);
                let lbl = locale.tr_fmt(
                    "Unhide all columns ({n})",
                    "取消隐藏全部列 ({n})",
                    "取消隱藏全部欄 ({n})",
                    &[("n", hidden_cols_cnt.to_string())],
                );
                list = list.child(popover_item_btn(&lbl, theme, move || {
                    dock_popover.set(OfficeDockPopover::None);
                    b_unhide_all_cols.send(OfficeUiCommand::ApplyEdits(vec![
                        OfficeEditOperation::XlsxSetColumnsHidden {
                            sheet_index: sheet_idx,
                            range_a1: None,
                            hidden: false,
                        },
                    ]));
                }));
            }

            list = list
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
                .child(popover_item_btn(
                    locale.tr(
                        "AutoFit selected row height",
                        "行高自适应 (AutoFit)",
                        "自動調整列高 (AutoFit)",
                    ),
                    theme,
                    move || {
                        dock_popover.set(OfficeDockPopover::None);
                        b_autofit_rows.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::XlsxAutoFitRows {
                                sheet_index: sheet_idx,
                                range_a1: r_autofit_rows.clone(),
                            },
                        ]));
                    },
                ))
                .child(popover_item_btn(
                    locale.tr("Set row height 28 pt", "设行高 28 pt", "設列高 28 pt"),
                    theme,
                    move || {
                        dock_popover.set(OfficeDockPopover::None);
                        b_row_h_28.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::XlsxSetRowHeight {
                                sheet_index: sheet_idx,
                                range_a1: r_row_h_28.clone(),
                                height_pt: Some(28),
                            },
                        ]));
                    },
                ))
                .child(popover_item_btn(
                    locale.tr("Set row height 40 pt", "设行高 40 pt", "設列高 40 pt"),
                    theme,
                    move || {
                        dock_popover.set(OfficeDockPopover::None);
                        b_row_h_40.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::XlsxSetRowHeight {
                                sheet_index: sheet_idx,
                                range_a1: r_row_h_40.clone(),
                                height_pt: Some(40),
                            },
                        ]));
                    },
                ))
                .child(popover_item_btn(
                    locale.tr("Reset default row height", "恢复默认行高", "重設預設列高"),
                    theme,
                    move || {
                        dock_popover.set(OfficeDockPopover::None);
                        b_row_h_reset.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::XlsxSetRowHeight {
                                sheet_index: sheet_idx,
                                range_a1: r_row_h_reset.clone(),
                                height_pt: None,
                            },
                        ]));
                    },
                ))
                .child(
                    view()
                        .w_full()
                        .h(px(1.0))
                        .my(px(2.0))
                        .bg(base.divider_border),
                )
                .child(popover_item_btn(
                    locale.tr(
                        "Insert or edit hyperlink",
                        "插入或编辑超链接",
                        "插入或編輯超連結",
                    ),
                    theme,
                    move || {
                        hyperlink_state
                            .url_draft
                            .set(active_cell_link.clone().unwrap_or_default());
                        hyperlink_state.label_draft.set(active_cell_disp.clone());
                        dock_popover.set(OfficeDockPopover::XlsxHyperlink);
                    },
                ))
                .child(popover_item_btn(
                    locale.tr("Multi-key sort", "多条件排序", "多條件排序"),
                    theme,
                    move || {
                        data_tools.sort_col_1.set(0);
                        data_tools.sort_col_2.set(None);
                        dock_popover.set(OfficeDockPopover::XlsxMultiSort);
                    },
                ))
                .child(popover_item_btn(
                    locale.tr("Text to columns", "数据分列", "資料分欄"),
                    theme,
                    move || {
                        dock_popover.set(OfficeDockPopover::XlsxSplitColumns);
                    },
                ))
                .child(popover_item_btn(
                    locale.tr("Cell comment", "单元格注释", "儲存格註解"),
                    theme,
                    move || {
                        data_tools.comment_draft.set(active_cell_comment.clone());
                        dock_popover.set(OfficeDockPopover::XlsxComment);
                    },
                ))
                .child(popover_item_btn(
                    locale.tr("Dropdown validation", "数据验证下拉", "資料驗證下拉"),
                    theme,
                    move || {
                        data_tools
                            .validation_options_draft
                            .set(active_cell_validation.clone());
                        dock_popover.set(OfficeDockPopover::XlsxDataValidation);
                    },
                ))
                .child(popover_item_btn(
                    locale.tr("Insert chart", "插入基础图表", "插入基礎圖表"),
                    theme,
                    move || {
                        dock_popover.set(OfficeDockPopover::XlsxInsertChart);
                    },
                ))
                .child(popover_item_btn(
                    locale.tr(
                        "Remove duplicate rows",
                        "删除重复行 (保留首行)",
                        "移除重複列 (保留首列)",
                    ),
                    theme,
                    move || {
                        dock_popover.set(OfficeDockPopover::None);
                        b_dedup.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::XlsxRemoveDuplicates {
                                sheet_index: sheet_idx,
                                range_a1: r_dedup.clone(),
                                has_header: true,
                            },
                        ]));
                    },
                ))
                .child(popover_item_btn(
                    locale.tr(
                        "Paste values only (Shift+Mod+V)",
                        "仅粘贴数值 (Shift+Mod+V)",
                        "僅貼上數值 (Shift+Mod+V)",
                    ),
                    theme,
                    move || {
                        dock_popover.set(OfficeDockPopover::None);
                        let b = Arc::clone(&b_paste_val);
                        let sel_anchor = sel_anchor_for_paste.clone();
                        spawn(async move {
                            let raw = clipboard_text().await;
                            let Some(matrix) =
                                crate::xlsx_grid::parse_clipboard_tabular_matrix(&raw)
                            else {
                                return;
                            };
                            let Some(planned) = crate::xlsx_grid::plan_xlsx_paste_target(
                                sel_anchor.as_deref(),
                                matrix,
                            ) else {
                                return;
                            };
                            b.send(OfficeUiCommand::ApplyEdits(vec![
                                OfficeEditOperation::XlsxSetRangeValues {
                                    sheet_index: sheet_idx,
                                    range_a1: planned.range_a1,
                                    values: planned.inputs,
                                },
                            ]));
                        });
                    },
                ))
                .child(popover_item_btn(
                    locale.tr("Transpose paste", "转置粘贴", "轉置貼上"),
                    theme,
                    move || {
                        dock_popover.set(OfficeDockPopover::None);
                        let b = Arc::clone(&b_paste_trans);
                        let sel_anchor = sel_anchor_for_trans.clone();
                        spawn(async move {
                            let raw = clipboard_text().await;
                            let Some(matrix) =
                                crate::xlsx_grid::parse_clipboard_tabular_matrix(&raw)
                            else {
                                return;
                            };
                            let transposed = crate::xlsx_grid::transpose_tabular_matrix(matrix);
                            let Some(planned) = crate::xlsx_grid::plan_xlsx_paste_target(
                                sel_anchor.as_deref(),
                                transposed,
                            ) else {
                                return;
                            };
                            b.send(OfficeUiCommand::ApplyEdits(vec![
                                OfficeEditOperation::XlsxSetRangeInputs {
                                    sheet_index: sheet_idx,
                                    range_a1: planned.range_a1,
                                    inputs: planned.inputs,
                                },
                            ]));
                        });
                    },
                ));

            popover_card_shell(244.0, theme)
                .child(scroll().w_full().max_h(px(360.0)).child(list))
                .into_element()
        }
        OfficeDockPopover::XlsxHyperlink => {
            let cell_a1 = range_a1.split(':').next().unwrap_or("A1").to_owned();
            let b_apply = Arc::clone(&bridge);
            let b_submit = Arc::clone(&bridge);
            let b_remove = bridge;
            let cell_apply = cell_a1.clone();
            let cell_submit = cell_a1.clone();
            let cell_remove = cell_a1.clone();

            popover_card_shell(272.0, theme)
                .child(
                    view()
                        .w_full()
                        .px(px(4.0))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            text(locale.tr("Cell hyperlink", "单元格超链接", "儲存格超連結"))
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(base.fg),
                        )
                        .child(
                            text(cell_a1)
                                .text_size(px(11.0))
                                .font_family(SharedString::from("monospace"))
                                .text_color(base.primary),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .h(px(28.0))
                        .px(px(8.0))
                        .rounded(px(6.0))
                        .bg(base.field_bg(false))
                        .border_1()
                        .border_color(base.input_border)
                        .flex_row()
                        .items_center()
                        .child(
                            input()
                                .value(move || hyperlink_state.url_draft.get())
                                .placeholder(locale.tr(
                                    "https://example.com",
                                    "输入链接地址 (https://example.com)",
                                    "輸入連結網址 (https://example.com)",
                                ))
                                .placeholder_color(base.fg_muted)
                                .caret_color(base.primary)
                                .text_size(px(11.5))
                                .text_color(base.fg)
                                .auto_focus(true)
                                .w_full()
                                .on_change(move |v: &str| {
                                    hyperlink_state.url_draft.set(v.to_owned());
                                })
                                .on_key_press(move |k: &str| {
                                    if k == "Escape" {
                                        dock_popover.set(OfficeDockPopover::None);
                                    }
                                })
                                .on_submit(move |v: &str| {
                                    let url = v.trim().to_owned();
                                    let label = hyperlink_state.label_draft.get_untracked();
                                    let label_opt =
                                        (!label.trim().is_empty()).then(|| label.trim().to_owned());
                                    dock_popover.set(OfficeDockPopover::None);
                                    b_submit.send(OfficeUiCommand::ApplyEdits(vec![
                                        OfficeEditOperation::XlsxSetHyperlink {
                                            sheet_index: sheet_idx,
                                            cell_a1: cell_submit.clone(),
                                            url: (!url.is_empty()).then_some(url),
                                            display_text: label_opt,
                                        },
                                    ]));
                                }),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .h(px(28.0))
                        .px(px(8.0))
                        .rounded(px(6.0))
                        .bg(base.field_bg(false))
                        .border_1()
                        .border_color(base.input_border)
                        .flex_row()
                        .items_center()
                        .child(
                            input()
                                .value(move || hyperlink_state.label_draft.get())
                                .placeholder(locale.tr(
                                    "Display text (optional)",
                                    "显示文本（可选）",
                                    "顯示文字（選填）",
                                ))
                                .placeholder_color(base.fg_muted)
                                .caret_color(base.primary)
                                .text_size(px(11.5))
                                .text_color(base.fg)
                                .w_full()
                                .on_change(move |v: &str| {
                                    hyperlink_state.label_draft.set(v.to_owned());
                                })
                                .on_key_press(move |k: &str| {
                                    if k == "Escape" {
                                        dock_popover.set(OfficeDockPopover::None);
                                    }
                                }),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .pt(px(4.0))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            button()
                                .on_press(move || {
                                    dock_popover.set(OfficeDockPopover::None);
                                    b_remove.send(OfficeUiCommand::ApplyEdits(vec![
                                        OfficeEditOperation::XlsxSetHyperlink {
                                            sheet_index: sheet_idx,
                                            cell_a1: cell_remove.clone(),
                                            url: None,
                                            display_text: None,
                                        },
                                    ]));
                                })
                                .h(px(26.0))
                                .px(px(9.0))
                                .rounded(px(7.0))
                                .bg(theme.sub_well_bg)
                                .hover(move |s| s.bg(base.surface_hover))
                                .flex_row()
                                .items_center()
                                .child(
                                    text(locale.tr("Remove", "移除链接", "移除連結"))
                                        .text_size(px(11.0))
                                        .text_color(base.fg_secondary),
                                ),
                        )
                        .child(
                            button()
                                .on_press(move || {
                                    let url = hyperlink_state.url_draft.get_untracked();
                                    let trimmed = url.trim().to_owned();
                                    let label = hyperlink_state.label_draft.get_untracked();
                                    let label_opt =
                                        (!label.trim().is_empty()).then(|| label.trim().to_owned());
                                    dock_popover.set(OfficeDockPopover::None);
                                    b_apply.send(OfficeUiCommand::ApplyEdits(vec![
                                        OfficeEditOperation::XlsxSetHyperlink {
                                            sheet_index: sheet_idx,
                                            cell_a1: cell_apply.clone(),
                                            url: (!trimmed.is_empty()).then_some(trimmed),
                                            display_text: label_opt,
                                        },
                                    ]));
                                })
                                .h(px(26.0))
                                .px(px(11.0))
                                .rounded(px(7.0))
                                .bg(base.primary)
                                .hover(move |s| s.bg(vibex_nsh_ui::with_alpha(base.primary, 0.90)))
                                .flex_row()
                                .items_center()
                                .child(
                                    text(locale.tr("Apply", "应用超链接", "套用超連結"))
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(base.primary_fg),
                                ),
                        ),
                )
                .into_element()
        }
        OfficeDockPopover::XlsxMultiSort => {
            let (sort_range, col_start, range_width) = if range_a1.contains(':') {
                let (c1, c2) = crate::bridge::parse_a1_range_zero_based(&range_a1)
                    .map(|(_, c1, _, c2)| (c1, c2))
                    .unwrap_or((0, 0));
                (range_a1.clone(), c1, c2.saturating_sub(c1) + 1)
            } else if let Some(vp) = snap.xlsx_viewport.as_ref() {
                let last_col_idx = vp.total_cols.saturating_sub(1);
                let last_col = crate::xlsx_grid::col_index_to_letters(last_col_idx);
                let last_row = vp.total_rows.max(2);
                (format!("A1:{last_col}{last_row}"), 0, last_col_idx + 1)
            } else {
                (range_a1.clone(), 0, 1)
            };
            let max_off = range_width.saturating_sub(1);
            let col1 = data_tools.sort_col_1.get().min(max_off);
            let asc1 = data_tools.sort_asc_1.get();
            let col2_opt = data_tools.sort_col_2.get().map(|c| c.min(max_off));
            let asc2 = data_tools.sort_asc_2.get();
            let has_header = data_tools.sort_has_header.get();
            let col1_ltr = crate::xlsx_grid::col_index_to_letters(col_start + col1);
            let col2_lbl = col2_opt
                .map(|c| crate::xlsx_grid::col_index_to_letters(col_start + c))
                .unwrap_or_else(|| locale.tr("None", "无", "無").to_owned());

            let b_apply = bridge;
            let r_apply = sort_range.clone();

            popover_card_shell(276.0, theme)
                .child(
                    view()
                        .w_full()
                        .px(px(4.0))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            text(locale.tr("Multi-key sort", "多条件排序", "多條件排序"))
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(base.fg),
                        )
                        .child(
                            text(sort_range)
                                .text_size(px(11.0))
                                .font_family(SharedString::from("monospace"))
                                .text_color(base.primary),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(4.0))
                        .child(
                            text(locale.tr("Primary", "主条件", "主條件"))
                                .text_size(px(11.0))
                                .text_color(base.fg_secondary),
                        )
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(3.0))
                                .child(pod_icon_btn(
                                    icons::chevron_left(),
                                    false,
                                    col1 == 0,
                                    theme,
                                    move || {
                                        if col1 > 0 {
                                            data_tools.sort_col_1.set(col1 - 1);
                                        }
                                    },
                                ))
                                .child(
                                    text(format!("{} {col1_ltr}", locale.tr("Col", "列", "欄")))
                                        .text_size(px(11.0))
                                        .font_family(SharedString::from("monospace"))
                                        .text_color(base.fg),
                                )
                                .child(pod_icon_btn(
                                    icons::chevron_right(),
                                    false,
                                    col1 >= max_off,
                                    theme,
                                    move || {
                                        if col1 < max_off {
                                            data_tools.sort_col_1.set(col1 + 1);
                                        }
                                    },
                                ))
                                .child(pod_text_btn(
                                    if asc1 {
                                        locale.tr("A→Z", "升序", "遞增")
                                    } else {
                                        locale.tr("Z→A", "降序", "遞減")
                                    },
                                    None,
                                    true,
                                    false,
                                    theme,
                                    move || data_tools.sort_asc_1.set(!asc1),
                                )),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(4.0))
                        .child(
                            text(locale.tr("Then by", "次条件", "次條件"))
                                .text_size(px(11.0))
                                .text_color(base.fg_secondary),
                        )
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(3.0))
                                .child(pod_icon_btn(
                                    icons::chevron_left(),
                                    false,
                                    col2_opt.is_none(),
                                    theme,
                                    move || match col2_opt {
                                        Some(0) => data_tools.sort_col_2.set(None),
                                        Some(c) => data_tools.sort_col_2.set(Some(c - 1)),
                                        None => {}
                                    },
                                ))
                                .child(
                                    text(col2_lbl)
                                        .text_size(px(11.0))
                                        .font_family(SharedString::from("monospace"))
                                        .text_color(base.fg),
                                )
                                .child(pod_icon_btn(
                                    icons::chevron_right(),
                                    false,
                                    col2_opt.is_some_and(|c| c >= max_off),
                                    theme,
                                    move || match col2_opt {
                                        None => data_tools.sort_col_2.set(Some(
                                            if max_off > 0 && col1 == 0 { 1 } else { 0 },
                                        )),
                                        Some(c) if c < max_off => {
                                            data_tools.sort_col_2.set(Some(c + 1));
                                        }
                                        _ => {}
                                    },
                                ))
                                .child(pod_text_btn(
                                    if asc2 {
                                        locale.tr("A→Z", "升序", "遞增")
                                    } else {
                                        locale.tr("Z→A", "降序", "遞減")
                                    },
                                    None,
                                    col2_opt.is_some(),
                                    col2_opt.is_none(),
                                    theme,
                                    move || data_tools.sort_asc_2.set(!asc2),
                                )),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .pt(px(4.0))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(pod_text_btn(
                            locale.tr("Header row", "首行为表头", "首列為表頭"),
                            Some(icons::check()),
                            has_header,
                            false,
                            theme,
                            move || data_tools.sort_has_header.set(!has_header),
                        ))
                        .child(
                            button()
                                .on_press(move || {
                                    let mut keys = vec![OfficeXlsxSortKey {
                                        col_offset: data_tools.sort_col_1.get_untracked(),
                                        ascending: data_tools.sort_asc_1.get_untracked(),
                                    }];
                                    if let Some(c2) = data_tools.sort_col_2.get_untracked() {
                                        keys.push(OfficeXlsxSortKey {
                                            col_offset: c2,
                                            ascending: data_tools.sort_asc_2.get_untracked(),
                                        });
                                    }
                                    let hdr = data_tools.sort_has_header.get_untracked();
                                    dock_popover.set(OfficeDockPopover::None);
                                    b_apply.send(OfficeUiCommand::ApplyEdits(vec![
                                        OfficeEditOperation::XlsxSortRangeMulti {
                                            sheet_index: sheet_idx,
                                            range_a1: r_apply.clone(),
                                            has_header: hdr,
                                            keys,
                                        },
                                    ]));
                                })
                                .h(px(26.0))
                                .px(px(11.0))
                                .rounded(px(7.0))
                                .bg(base.primary)
                                .hover(move |s| s.bg(vibex_nsh_ui::with_alpha(base.primary, 0.90)))
                                .flex_row()
                                .items_center()
                                .child(
                                    text(locale.tr("Sort", "执行排序", "執行排序"))
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(base.primary_fg),
                                ),
                        ),
                )
                .into_element()
        }
        OfficeDockPopover::XlsxSplitColumns => {
            let cur_delim = data_tools.split_delimiter_draft.get();
            let merge_consec = data_tools.split_merge_consecutive.get();
            let b_apply = bridge;
            let r_apply = range_a1.clone();

            let mut preset_row = view().w_full().flex_row().flex_wrap().gap(px(4.0));
            for (d_val, d_lbl) in [
                (",", locale.tr("Comma ,", "逗号 ,", "逗號 ,")),
                (";", locale.tr("Semicolon ;", "分号 ;", "分號 ;")),
                ("\t", locale.tr("Tab", "制表符", "Tab")),
                (" ", locale.tr("Space", "空格", "空格")),
                ("|", locale.tr("Pipe |", "竖线 |", "豎線 |")),
            ] {
                let d_owned = d_val.to_owned();
                let active = cur_delim == d_val;
                preset_row =
                    preset_row.child(pod_text_btn(d_lbl, None, active, false, theme, move || {
                        data_tools.split_delimiter_draft.set(d_owned.clone())
                    }));
            }

            popover_card_shell(272.0, theme)
                .child(
                    view()
                        .w_full()
                        .px(px(4.0))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            text(locale.tr("Text to columns", "数据分列", "資料分欄"))
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(base.fg),
                        )
                        .child(
                            text(range_a1)
                                .text_size(px(11.0))
                                .font_family(SharedString::from("monospace"))
                                .text_color(base.primary),
                        ),
                )
                .child(preset_row)
                .child(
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
                                .value(move || data_tools.split_delimiter_draft.get())
                                .placeholder(locale.tr(
                                    "Custom delimiter",
                                    "自定义分隔符",
                                    "自訂分隔符號",
                                ))
                                .placeholder_color(base.fg_muted)
                                .caret_color(base.primary)
                                .text_size(px(11.5))
                                .text_color(base.fg)
                                .w_full()
                                .on_change(move |v: &str| {
                                    data_tools.split_delimiter_draft.set(v.to_owned());
                                })
                                .on_key_press(move |k: &str| {
                                    if k == "Escape" {
                                        dock_popover.set(OfficeDockPopover::None);
                                    }
                                }),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .pt(px(4.0))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(pod_text_btn(
                            locale.tr("Merge consecutive", "合并连续分隔符", "合併連續分隔"),
                            Some(icons::check()),
                            merge_consec,
                            false,
                            theme,
                            move || data_tools.split_merge_consecutive.set(!merge_consec),
                        ))
                        .child(
                            button()
                                .on_press(move || {
                                    let delim = data_tools.split_delimiter_draft.get_untracked();
                                    if delim.is_empty() {
                                        return;
                                    }
                                    let mc = data_tools.split_merge_consecutive.get_untracked();
                                    dock_popover.set(OfficeDockPopover::None);
                                    b_apply.send(OfficeUiCommand::ApplyEdits(vec![
                                        OfficeEditOperation::XlsxSplitTextToColumns {
                                            sheet_index: sheet_idx,
                                            range_a1: r_apply.clone(),
                                            delimiter: delim,
                                            merge_consecutive: mc,
                                            trim_whitespace: true,
                                        },
                                    ]));
                                })
                                .h(px(26.0))
                                .px(px(11.0))
                                .rounded(px(7.0))
                                .bg(base.primary)
                                .hover(move |s| s.bg(vibex_nsh_ui::with_alpha(base.primary, 0.90)))
                                .flex_row()
                                .items_center()
                                .child(
                                    text(locale.tr("Split", "执行分列", "執行分欄"))
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(base.primary_fg),
                                ),
                        ),
                )
                .into_element()
        }
        OfficeDockPopover::XlsxComment => {
            let cell_a1 = range_a1.split(':').next().unwrap_or("A1").to_owned();
            let b_apply = Arc::clone(&bridge);
            let b_remove = bridge;
            let cell_apply = cell_a1.clone();
            let cell_remove = cell_a1.clone();

            popover_card_shell(276.0, theme)
                .child(
                    view()
                        .w_full()
                        .px(px(4.0))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            text(locale.tr("Cell comment", "单元格注释", "儲存格註解"))
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(base.fg),
                        )
                        .child(
                            text(cell_a1)
                                .text_size(px(11.0))
                                .font_family(SharedString::from("monospace"))
                                .text_color(base.primary),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .min_h(px(64.0))
                        .p(px(8.0))
                        .rounded(px(6.0))
                        .bg(base.field_bg(false))
                        .border_1()
                        .border_color(base.input_border)
                        .child(
                            input()
                                .multiline(true)
                                .value(move || data_tools.comment_draft.get())
                                .placeholder(locale.tr(
                                    "Enter note or commentary for this cell",
                                    "输入单元格说明或审阅注释",
                                    "輸入儲存格說明或註解",
                                ))
                                .placeholder_color(base.fg_muted)
                                .caret_color(base.primary)
                                .text_size(px(11.5))
                                .text_color(base.fg)
                                .auto_focus(true)
                                .w_full()
                                .on_change(move |v: &str| {
                                    data_tools.comment_draft.set(v.to_owned());
                                })
                                .on_key_press(move |k: &str| {
                                    if k == "Escape" {
                                        dock_popover.set(OfficeDockPopover::None);
                                    }
                                }),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .pt(px(4.0))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            button()
                                .on_press(move || {
                                    dock_popover.set(OfficeDockPopover::None);
                                    b_remove.send(OfficeUiCommand::ApplyEdits(vec![
                                        OfficeEditOperation::XlsxSetCellComment {
                                            sheet_index: sheet_idx,
                                            cell_a1: cell_remove.clone(),
                                            text: None,
                                            author: None,
                                        },
                                    ]));
                                })
                                .h(px(26.0))
                                .px(px(9.0))
                                .rounded(px(7.0))
                                .bg(theme.sub_well_bg)
                                .hover(move |s| s.bg(base.surface_hover))
                                .flex_row()
                                .items_center()
                                .child(
                                    text(locale.tr("Remove", "移除注释", "移除註解"))
                                        .text_size(px(11.0))
                                        .text_color(base.fg_secondary),
                                ),
                        )
                        .child(
                            button()
                                .on_press(move || {
                                    let txt = data_tools.comment_draft.get_untracked();
                                    let trimmed = txt.trim().to_owned();
                                    dock_popover.set(OfficeDockPopover::None);
                                    b_apply.send(OfficeUiCommand::ApplyEdits(vec![
                                        OfficeEditOperation::XlsxSetCellComment {
                                            sheet_index: sheet_idx,
                                            cell_a1: cell_apply.clone(),
                                            text: (!trimmed.is_empty()).then_some(trimmed),
                                            author: Some("Vibex".to_owned()),
                                        },
                                    ]));
                                })
                                .h(px(26.0))
                                .px(px(11.0))
                                .rounded(px(7.0))
                                .bg(base.primary)
                                .hover(move |s| s.bg(vibex_nsh_ui::with_alpha(base.primary, 0.90)))
                                .flex_row()
                                .items_center()
                                .child(
                                    text(locale.tr("Save", "保存注释", "儲存註解"))
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(base.primary_fg),
                                ),
                        ),
                )
                .into_element()
        }
        OfficeDockPopover::XlsxDataValidation => {
            let b_apply = Arc::clone(&bridge);
            let b_clear = bridge;
            let r_apply = range_a1.clone();
            let r_clear = range_a1.clone();

            let mut quick_row = view().w_full().flex_row().flex_wrap().gap(px(4.0));
            for (preset_val, lbl) in [
                (
                    locale.tr("Yes, No", "是, 否", "是, 否"),
                    locale.tr("Yes/No", "是 / 否", "是 / 否"),
                ),
                (
                    locale.tr(
                        "To do, In progress, Done",
                        "待办, 进行中, 已完成",
                        "待辦, 進行中, 已完成",
                    ),
                    locale.tr("Status", "任务状态", "任務狀態"),
                ),
                (
                    locale.tr("High, Medium, Low", "高, 中, 低", "高, 中, 低"),
                    locale.tr("Priority", "高 / 中 / 低", "高 / 中 / 低"),
                ),
            ] {
                let pv = preset_val.to_owned();
                quick_row =
                    quick_row.child(pod_text_btn(lbl, None, false, false, theme, move || {
                        data_tools.validation_options_draft.set(pv.clone());
                    }));
            }

            popover_card_shell(280.0, theme)
                .child(
                    view()
                        .w_full()
                        .px(px(4.0))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            text(locale.tr(
                                "Dropdown list validation",
                                "数据验证下拉列表",
                                "資料驗證下拉清單",
                            ))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(base.fg),
                        )
                        .child(
                            text(range_a1)
                                .text_size(px(11.0))
                                .font_family(SharedString::from("monospace"))
                                .text_color(base.primary),
                        ),
                )
                .child(quick_row)
                .child(
                    view()
                        .w_full()
                        .h(px(28.0))
                        .px(px(8.0))
                        .rounded(px(6.0))
                        .bg(base.field_bg(false))
                        .border_1()
                        .border_color(base.input_border)
                        .flex_row()
                        .items_center()
                        .child(
                            input()
                                .value(move || data_tools.validation_options_draft.get())
                                .placeholder(locale.tr(
                                    "Comma-separated items (e.g. Open, Done)",
                                    "逗号分隔选项（如：待办, 进行中, 已完成）",
                                    "逗號分隔選項（如：待辦, 進行中, 已完成）",
                                ))
                                .placeholder_color(base.fg_muted)
                                .caret_color(base.primary)
                                .text_size(px(11.5))
                                .text_color(base.fg)
                                .auto_focus(true)
                                .w_full()
                                .on_change(move |v: &str| {
                                    data_tools.validation_options_draft.set(v.to_owned());
                                })
                                .on_key_press(move |k: &str| {
                                    if k == "Escape" {
                                        dock_popover.set(OfficeDockPopover::None);
                                    }
                                }),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .pt(px(4.0))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            button()
                                .on_press(move || {
                                    dock_popover.set(OfficeDockPopover::None);
                                    b_clear.send(OfficeUiCommand::ApplyEdits(vec![
                                        OfficeEditOperation::XlsxSetDataValidation {
                                            sheet_index: sheet_idx,
                                            range_a1: r_clear.clone(),
                                            options: None,
                                            allow_blank: true,
                                        },
                                    ]));
                                })
                                .h(px(26.0))
                                .px(px(9.0))
                                .rounded(px(7.0))
                                .bg(theme.sub_well_bg)
                                .hover(move |s| s.bg(base.surface_hover))
                                .flex_row()
                                .items_center()
                                .child(
                                    text(locale.tr("Clear", "清除验证", "清除驗證"))
                                        .text_size(px(11.0))
                                        .text_color(base.fg_secondary),
                                ),
                        )
                        .child(
                            button()
                                .on_press(move || {
                                    let raw = data_tools.validation_options_draft.get_untracked();
                                    let opts: Vec<String> = raw
                                        .split([',', '，', '\n'])
                                        .map(|s| s.trim().to_owned())
                                        .filter(|s| !s.is_empty())
                                        .collect();
                                    dock_popover.set(OfficeDockPopover::None);
                                    b_apply.send(OfficeUiCommand::ApplyEdits(vec![
                                        OfficeEditOperation::XlsxSetDataValidation {
                                            sheet_index: sheet_idx,
                                            range_a1: r_apply.clone(),
                                            options: (!opts.is_empty()).then_some(opts),
                                            allow_blank: true,
                                        },
                                    ]));
                                })
                                .h(px(26.0))
                                .px(px(11.0))
                                .rounded(px(7.0))
                                .bg(base.primary)
                                .hover(move |s| s.bg(vibex_nsh_ui::with_alpha(base.primary, 0.90)))
                                .flex_row()
                                .items_center()
                                .child(
                                    text(locale.tr("Apply", "应用下拉", "套用下拉"))
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(base.primary_fg),
                                ),
                        ),
                )
                .into_element()
        }
        OfficeDockPopover::XlsxValidationPick => {
            let cell_a1 = range_a1.split(':').next().unwrap_or("A1").to_owned();
            let options = active_xlsx_cell_state(snap)
                .and_then(|c| c.validation_options.clone())
                .unwrap_or_default();
            let mut col = popover_card_shell(216.0, theme).child(
                view()
                    .w_full()
                    .px(px(6.0))
                    .pb(px(2.0))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        text(locale.tr("Select value", "选择下拉值", "選擇下拉值"))
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(base.fg),
                    )
                    .child(
                        text(cell_a1.clone())
                            .text_size(px(10.5))
                            .font_family(SharedString::from("monospace"))
                            .text_color(base.primary),
                    ),
            );
            for opt in options {
                let b = Arc::clone(&bridge);
                let ca1 = cell_a1.clone();
                let val = opt.clone();
                col = col.child(popover_item_btn(&opt, theme, move || {
                    dock_popover.set(OfficeDockPopover::None);
                    b.send(OfficeUiCommand::ApplyEdits(vec![
                        OfficeEditOperation::XlsxSetCellInput {
                            sheet_index: sheet_idx,
                            cell_a1: ca1.clone(),
                            input: val.clone(),
                        },
                    ]));
                }));
            }
            col.into_element()
        }
        OfficeDockPopover::XlsxInsertChart => {
            let cur_kind = data_tools.chart_kind.get();
            let b_apply = bridge;
            let data_range = if range_a1.contains(':') {
                range_a1.clone()
            } else if let Some(vp) = snap.xlsx_viewport.as_ref() {
                let last_col =
                    crate::xlsx_grid::col_index_to_letters(vp.total_cols.saturating_sub(1));
                let last_row = vp.total_rows.max(2);
                format!("A1:{last_col}{last_row}")
            } else {
                range_a1.clone()
            };
            let r_apply = data_range.clone();

            let mut kind_row = view().w_full().flex_row().flex_wrap().gap(px(4.0));
            for (k_id, k_lbl) in [
                ("column", locale.tr("Column", "柱状图", "直條圖")),
                ("bar", locale.tr("Bar", "条形图", "橫條圖")),
                ("line", locale.tr("Line", "折线图", "折線圖")),
                ("area", locale.tr("Area", "面积图", "區域圖")),
                ("pie", locale.tr("Pie", "饼图", "圓餅圖")),
            ] {
                let active = cur_kind.as_ref() == k_id;
                let k_shared = SharedString::from(k_id);
                kind_row =
                    kind_row.child(pod_text_btn(k_lbl, None, active, false, theme, move || {
                        data_tools.chart_kind.set(k_shared.clone())
                    }));
            }

            popover_card_shell(276.0, theme)
                .child(
                    view()
                        .w_full()
                        .px(px(4.0))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            text(locale.tr("Insert chart", "插入基础图表", "插入基礎圖表"))
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(base.fg),
                        )
                        .child(
                            text(data_range)
                                .text_size(px(11.0))
                                .font_family(SharedString::from("monospace"))
                                .text_color(base.primary),
                        ),
                )
                .child(kind_row)
                .child(
                    view()
                        .w_full()
                        .h(px(28.0))
                        .px(px(8.0))
                        .rounded(px(6.0))
                        .bg(base.field_bg(false))
                        .border_1()
                        .border_color(base.input_border)
                        .flex_row()
                        .items_center()
                        .child(
                            input()
                                .value(move || data_tools.chart_title_draft.get())
                                .placeholder(locale.tr(
                                    "Chart title (optional)",
                                    "图表标题（可选）",
                                    "圖表標題（選填）",
                                ))
                                .placeholder_color(base.fg_muted)
                                .caret_color(base.primary)
                                .text_size(px(11.5))
                                .text_color(base.fg)
                                .w_full()
                                .on_change(move |v: &str| {
                                    data_tools.chart_title_draft.set(v.to_owned());
                                })
                                .on_key_press(move |k: &str| {
                                    if k == "Escape" {
                                        dock_popover.set(OfficeDockPopover::None);
                                    }
                                }),
                        ),
                )
                .child(
                    view().w_full().pt(px(4.0)).flex_row().justify_end().child(
                        button()
                            .on_press(move || {
                                let kind = data_tools.chart_kind.get_untracked().to_string();
                                let raw_title = data_tools.chart_title_draft.get_untracked();
                                let title = (!raw_title.trim().is_empty())
                                    .then(|| raw_title.trim().to_owned());
                                dock_popover.set(OfficeDockPopover::None);
                                b_apply.send(OfficeUiCommand::ApplyEdits(vec![
                                    OfficeEditOperation::XlsxInsertChart {
                                        sheet_index: sheet_idx,
                                        data_range_a1: r_apply.clone(),
                                        chart_kind: kind,
                                        title,
                                        anchor_cell_a1: None,
                                    },
                                ]));
                            })
                            .h(px(26.0))
                            .px(px(12.0))
                            .rounded(px(7.0))
                            .bg(base.primary)
                            .hover(move |s| s.bg(vibex_nsh_ui::with_alpha(base.primary, 0.90)))
                            .flex_row()
                            .items_center()
                            .child(
                                text(locale.tr("Insert chart", "插入图表", "插入圖表"))
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(base.primary_fg),
                            ),
                    ),
                )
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
            let duplicate_bridge = Arc::clone(&bridge);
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

            let mut tab_color_row = view()
                .w_full()
                .pt(px(4.0))
                .flex_row()
                .items_center()
                .gap(px(5.0));
            for (hex_opt, swatch_rgb, label) in [
                (None, 0x000000u32, locale.tr("None", "无色", "無色")),
                (Some("#DC2626"), 0xDC2626, "Red"),
                (Some("#D97706"), 0xD97706, "Amber"),
                (Some("#16A34A"), 0x16A34A, "Green"),
                (Some("#2563EB"), 0x2563EB, "Blue"),
                (Some("#7C3AED"), 0x7C3AED, "Violet"),
                (Some("#475569"), 0x475569, "Slate"),
            ] {
                let b_tc = Arc::clone(&bridge);
                let is_none = hex_opt.is_none();
                let color_val = hex_opt.map(str::to_owned);
                let swatch: AnyElement = if is_none {
                    text(label)
                        .text_size(px(10.5))
                        .text_color(base.fg_secondary)
                        .into_element()
                } else {
                    view()
                        .size(px(16.0))
                        .rounded(px(4.5))
                        .bg(rgb(swatch_rgb))
                        .border_1()
                        .border_color(theme.paper_border)
                        .into_element()
                };
                tab_color_row = tab_color_row.child(
                    button()
                        .on_press(move || {
                            dock_popover.set(OfficeDockPopover::None);
                            b_tc.send(OfficeUiCommand::ApplyEdits(vec![
                                OfficeEditOperation::XlsxSetSheetTabColor {
                                    sheet_index: sheet_idx,
                                    color: color_val.clone(),
                                },
                            ]));
                        })
                        .h(px(24.0))
                        .px(px(if is_none { 6.0 } else { 3.5 }))
                        .rounded(px(6.0))
                        .hover(move |s| s.bg(base.surface_hover))
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .child(swatch),
                );
            }
            card = card
                .child(
                    view()
                        .w_full()
                        .h(px(1.0))
                        .my(px(2.0))
                        .bg(base.divider_border),
                )
                .child(
                    text(locale.tr("Tab color", "工作表标签色", "工作表標籤色"))
                        .text_size(px(10.5))
                        .text_color(base.fg_muted),
                )
                .child(tab_color_row);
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
            let mut col = popover_card_shell(216.0, theme);
            for (preset, text_seed, fill_opt, label) in [
                (
                    "roundRect",
                    Some(locale.tr("Key takeaway", "核心结论", "核心結論")),
                    Some("#EEF2FF"),
                    locale.tr("Rounded card", "圆角卡片矩形", "圓角卡片矩形"),
                ),
                (
                    "rect",
                    Some(locale.tr("Section title", "模块标题", "模組標題")),
                    Some("#EEF2FF"),
                    locale.tr("Rectangle", "标准矩形", "標準矩形"),
                ),
                (
                    "ellipse",
                    Some(locale.tr("Highlight", "重点", "重點")),
                    Some("#FEF3C7"),
                    locale.tr("Ellipse badge", "椭圆节点", "橢圓節點"),
                ),
                (
                    "rightArrow",
                    Some(locale.tr("Next step", "演进方向", "演進方向")),
                    Some("#DCFCE7"),
                    locale.tr("Right arrow", "流向箭头", "流向箭頭"),
                ),
                (
                    "line",
                    None,
                    None,
                    locale.tr("Connector line", "直线连接线", "直線連接線"),
                ),
                (
                    "diamond",
                    Some(locale.tr("Decision", "决策", "決策")),
                    Some("#FFE4E6"),
                    locale.tr("Diamond", "决策菱形", "決策菱形"),
                ),
                (
                    "star5",
                    Some(locale.tr("Key point", "亮点", "亮點")),
                    Some("#FEF3C7"),
                    locale.tr("Five-point star", "五角星标记", "五角星標記"),
                ),
                (
                    "wedgeRoundRectCallout",
                    Some(locale.tr("Callout note", "关键批注", "關鍵註解")),
                    Some("#EEF2FF"),
                    locale.tr("Callout bubble", "说明气泡", "說明氣泡"),
                ),
            ] {
                let b = Arc::clone(&bridge);
                let p = preset.to_owned();
                let seed = text_seed.map(str::to_owned);
                let fill = fill_opt.map(str::to_owned);
                col = col.child(popover_item_btn(label, theme, move || {
                    dock_popover.set(OfficeDockPopover::None);
                    b.send(OfficeUiCommand::ApplyEdits(vec![
                        OfficeEditOperation::PptxAddPresetShape {
                            slide_index: slide_idx,
                            geometry: p.clone(),
                            text: seed.clone(),
                            fill_color: fill.clone(),
                        },
                    ]));
                }));
            }
            col.into_element()
        }
        OfficeDockPopover::PptxInsertImage => {
            let slide_idx = snap.active_page_or_slide;
            let cur_w = pptx_tools.image_width_pt.get();
            let mut width_row = view().w_full().flex_row().items_center().gap(px(4.0));
            for w_pt in [240u16, 360, 480] {
                width_row = width_row.child(pod_text_btn(
                    format!("{w_pt}pt"),
                    None,
                    cur_w == w_pt,
                    snap.busy,
                    theme,
                    move || pptx_tools.image_width_pt.set(w_pt),
                ));
            }
            let b_submit = Arc::clone(&bridge);
            let b_ins = bridge;
            popover_card_shell(296.0, theme)
                .child(
                    text(locale.tr(
                        "Insert picture from workspace",
                        "从工作区插入幻灯片图片",
                        "從工作區插入投影片圖片",
                    ))
                    .text_size(px(11.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(base.fg),
                )
                .child(
                    view()
                        .w_full()
                        .h(px(28.0))
                        .px(px(8.0))
                        .rounded(px(7.0))
                        .bg(base.field_bg(false))
                        .border_1()
                        .border_color(base.input_border)
                        .flex_row()
                        .items_center()
                        .child(
                            input()
                                .value(move || pptx_tools.image_path_draft.get())
                                .placeholder(locale.tr(
                                    "Workspace path (e.g. assets/hero.png)",
                                    "工作区图片路径（如 assets/hero.png）",
                                    "工作區圖片路徑（如 assets/hero.png）",
                                ))
                                .placeholder_color(base.fg_muted)
                                .caret_color(base.primary)
                                .text_size(px(11.5))
                                .text_color(base.fg)
                                .auto_focus(true)
                                .w_full()
                                .on_change(move |v: &str| {
                                    pptx_tools.image_path_draft.set(v.to_owned())
                                })
                                .on_key_press(move |k: &str| {
                                    if k == "Escape" {
                                        dock_popover.set(OfficeDockPopover::None);
                                    }
                                })
                                .on_submit(move |v: &str| {
                                    let path_val = v.trim().to_owned();
                                    if path_val.is_empty() {
                                        return;
                                    }
                                    let w_pt = pptx_tools.image_width_pt.get_untracked();
                                    dock_popover.set(OfficeDockPopover::None);
                                    b_submit.send(OfficeUiCommand::ApplyEdits(vec![
                                        OfficeEditOperation::PptxInsertImage {
                                            slide_index: slide_idx,
                                            image_path: Some(path_val),
                                            data_base64: None,
                                            mime_type: None,
                                            x_pt: None,
                                            y_pt: None,
                                            width_pt: Some(w_pt),
                                            height_pt: None,
                                            name: None,
                                        },
                                    ]));
                                }),
                        ),
                )
                .child(
                    text(locale.tr("Initial width", "初始宽度", "初始寬度"))
                        .text_size(px(10.5))
                        .text_color(base.fg_muted),
                )
                .child(width_row)
                .child(
                    view()
                        .w_full()
                        .pt(px(4.0))
                        .flex_row()
                        .justify_end()
                        .gap(px(6.0))
                        .child(pod_text_btn(
                            locale.tr("Cancel", "取消", "取消"),
                            None,
                            false,
                            false,
                            theme,
                            move || dock_popover.set(OfficeDockPopover::None),
                        ))
                        .child(
                            button()
                                .on_press(move || {
                                    let path_val = pptx_tools
                                        .image_path_draft
                                        .get_untracked()
                                        .trim()
                                        .to_owned();
                                    if path_val.is_empty() {
                                        return;
                                    }
                                    let w_pt = pptx_tools.image_width_pt.get_untracked();
                                    dock_popover.set(OfficeDockPopover::None);
                                    b_ins.send(OfficeUiCommand::ApplyEdits(vec![
                                        OfficeEditOperation::PptxInsertImage {
                                            slide_index: slide_idx,
                                            image_path: Some(path_val),
                                            data_base64: None,
                                            mime_type: None,
                                            x_pt: None,
                                            y_pt: None,
                                            width_pt: Some(w_pt),
                                            height_pt: None,
                                            name: None,
                                        },
                                    ]));
                                })
                                .h(px(26.0))
                                .px(px(11.0))
                                .rounded(px(7.0))
                                .bg(base.primary)
                                .flex_row()
                                .items_center()
                                .child(
                                    text(locale.tr("Insert image", "插入图片", "插入圖片"))
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(base.primary_fg),
                                ),
                        ),
                )
                .into_element()
        }
        OfficeDockPopover::PptxInsertTable => {
            let slide_idx = snap.active_page_or_slide;
            let cur_rows = pptx_tools.table_rows.get().clamp(1, 12);
            let cur_cols = pptx_tools.table_cols.get().clamp(1, 10);

            let mut presets = view().w_full().flex_row().items_center().gap(px(4.0));
            for (r, c) in [(2usize, 2usize), (3, 3), (4, 3), (5, 4)] {
                let b_pre = Arc::clone(&bridge);
                presets = presets.child(pod_text_btn(
                    format!("{r}×{c}"),
                    None,
                    false,
                    snap.busy,
                    theme,
                    move || {
                        dock_popover.set(OfficeDockPopover::None);
                        b_pre.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::PptxInsertTable {
                                slide_index: slide_idx,
                                rows: r,
                                cols: c,
                                headers: None,
                                x_pt: None,
                                y_pt: None,
                                width_pt: None,
                                height_pt: None,
                            },
                        ]));
                    },
                ));
            }

            let stepper_row = view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            text(locale.tr("Rows", "行数", "列數"))
                                .text_size(px(11.0))
                                .text_color(base.fg_secondary),
                        )
                        .child(pod_icon_btn(
                            icons::minus(),
                            false,
                            cur_rows <= 1,
                            theme,
                            move || pptx_tools.table_rows.set(cur_rows.saturating_sub(1).max(1)),
                        ))
                        .child(
                            text(format!("{cur_rows}"))
                                .px(px(4.0))
                                .text_size(px(11.5))
                                .tabular_nums()
                                .font_family(SharedString::from("monospace"))
                                .text_color(base.fg),
                        )
                        .child(pod_icon_btn(
                            icons::plus(),
                            false,
                            cur_rows >= 12,
                            theme,
                            move || pptx_tools.table_rows.set((cur_rows + 1).min(12)),
                        )),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            text(locale.tr("Cols", "列数", "欄數"))
                                .text_size(px(11.0))
                                .text_color(base.fg_secondary),
                        )
                        .child(pod_icon_btn(
                            icons::minus(),
                            false,
                            cur_cols <= 1,
                            theme,
                            move || pptx_tools.table_cols.set(cur_cols.saturating_sub(1).max(1)),
                        ))
                        .child(
                            text(format!("{cur_cols}"))
                                .px(px(4.0))
                                .text_size(px(11.5))
                                .tabular_nums()
                                .font_family(SharedString::from("monospace"))
                                .text_color(base.fg),
                        )
                        .child(pod_icon_btn(
                            icons::plus(),
                            false,
                            cur_cols >= 10,
                            theme,
                            move || pptx_tools.table_cols.set((cur_cols + 1).min(10)),
                        )),
                );

            let b_ins = bridge;
            popover_card_shell(278.0, theme)
                .child(
                    text(locale.tr(
                        "Insert native PowerPoint table",
                        "插入原生幻灯片表格",
                        "插入原生投影片表格",
                    ))
                    .text_size(px(11.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(base.fg),
                )
                .child(
                    text(locale.tr("Quick presets", "常用尺寸", "常用尺寸"))
                        .text_size(px(10.5))
                        .text_color(base.fg_muted),
                )
                .child(presets)
                .child(
                    view()
                        .w_full()
                        .pt(px(4.0))
                        .border_t_1()
                        .border_color(base.divider_border)
                        .child(stepper_row),
                )
                .child(
                    view()
                        .w_full()
                        .pt(px(4.0))
                        .flex_row()
                        .justify_end()
                        .gap(px(6.0))
                        .child(pod_text_btn(
                            locale.tr("Cancel", "取消", "取消"),
                            None,
                            false,
                            false,
                            theme,
                            move || dock_popover.set(OfficeDockPopover::None),
                        ))
                        .child(
                            button()
                                .on_press(move || {
                                    let rows = pptx_tools.table_rows.get_untracked().clamp(1, 12);
                                    let cols = pptx_tools.table_cols.get_untracked().clamp(1, 10);
                                    dock_popover.set(OfficeDockPopover::None);
                                    b_ins.send(OfficeUiCommand::ApplyEdits(vec![
                                        OfficeEditOperation::PptxInsertTable {
                                            slide_index: slide_idx,
                                            rows,
                                            cols,
                                            headers: None,
                                            x_pt: None,
                                            y_pt: None,
                                            width_pt: None,
                                            height_pt: None,
                                        },
                                    ]));
                                })
                                .h(px(26.0))
                                .px(px(11.0))
                                .rounded(px(7.0))
                                .bg(base.primary)
                                .flex_row()
                                .items_center()
                                .child(
                                    text(locale.tr("Insert table", "插入表格", "插入表格"))
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(base.primary_fg),
                                ),
                        ),
                )
                .into_element()
        }
        OfficeDockPopover::PptxSlideLayout => {
            let slide_idx = snap.active_page_or_slide;
            let (layouts, current_layout_part) = snap
                .document
                .as_ref()
                .and_then(|doc| match &doc.summary {
                    OfficeFormatSummary::Pptx(p) => Some((
                        p.layouts.clone(),
                        p.slides
                            .get(slide_idx)
                            .and_then(|s| s.layout_part_path.clone()),
                    )),
                    _ => None,
                })
                .unwrap_or_default();

            let mut list = view().w_full().flex_col().gap(px(2.0));
            if layouts.is_empty() {
                list = list.child(
                    text(locale.tr(
                        "No slide layouts in deck",
                        "当前演示文稿未定义额外母版版式",
                        "目前簡報未定義額外母片版面",
                    ))
                    .p(px(6.0))
                    .text_size(px(11.0))
                    .text_color(base.fg_muted),
                );
            } else {
                for layout in layouts {
                    let is_active = current_layout_part
                        .as_deref()
                        .is_some_and(|p| p == layout.part_path);
                    let b_lay = Arc::clone(&bridge);
                    let part_path = layout.part_path.clone();
                    let type_badge = layout
                        .layout_type
                        .clone()
                        .filter(|t| !t.eq_ignore_ascii_case(&layout.name));
                    let mut row = button()
                        .on_press(move || {
                            dock_popover.set(OfficeDockPopover::None);
                            b_lay.send(OfficeUiCommand::ApplyEdits(vec![
                                OfficeEditOperation::PptxSetSlideLayout {
                                    slide_index: slide_idx,
                                    layout_part_path: part_path.clone(),
                                },
                            ]));
                        })
                        .w_full()
                        .h(px(28.0))
                        .px(px(8.0))
                        .rounded(px(7.0))
                        .bg(if is_active {
                            theme.selection_wash
                        } else {
                            rgba(0x00000000).into()
                        })
                        .hover(move |s| s.bg(base.surface_hover))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            text(layout.name)
                                .flex_1()
                                .min_w(px(0.0))
                                .text_size(px(11.5))
                                .font_weight(if is_active {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(if is_active { base.primary } else { base.fg })
                                .truncate(),
                        );
                    if let Some(tb) = type_badge {
                        row = row.child(
                            text(tb)
                                .text_size(px(10.0))
                                .font_family(SharedString::from("monospace"))
                                .text_color(base.fg_muted),
                        );
                    }
                    if is_active {
                        row = row.child(
                            svg(icons::check())
                                .size(px(12.0))
                                .flex_shrink_0()
                                .text_color(base.primary),
                        );
                    }
                    list = list.child(row);
                }
            }

            popover_card_shell(246.0, theme)
                .child(
                    text(locale.tr("Slide layout", "切换幻灯片版式", "切換投影片版面"))
                        .px(px(4.0))
                        .pb(px(2.0))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(base.fg),
                )
                .child(scroll().w_full().max_h(px(220.0)).child(list))
                .into_element()
        }
        OfficeDockPopover::PptxSlideBackground => {
            let slide_idx = snap.active_page_or_slide;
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
                (
                    None,
                    0x000000u32,
                    locale.tr("Layout", "默认板式", "預設版面"),
                ),
                (Some("#FFFFFF"), 0xFFFFFF, "Paper"),
                (Some("#F8FAFC"), 0xF8FAFC, "Cloud"),
                (Some("#FFFBEB"), 0xFFFBEB, "Warm"),
                (Some("#EEF2FF"), 0xEEF2FF, "Indigo"),
                (Some("#1E293B"), 0x1E293B, "Slate"),
                (Some("#0F172A"), 0x0F172A, "Midnight"),
            ] {
                let b = Arc::clone(&bridge);
                let is_default = hex_opt.is_none();
                let fill = hex_opt.map(str::to_owned);
                let swatch: AnyElement = if is_default {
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
                                OfficeEditOperation::PptxSetSlideBackground {
                                    slide_index: slide_idx,
                                    fill_color: fill.clone(),
                                },
                            ]));
                        })
                        .h(px(26.0))
                        .px(px(if is_default { 8.0 } else { 4.0 }))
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

fn parse_hex_u32(hex: &str) -> Option<u32> {
    let cleaned = hex.trim().trim_start_matches('#');
    let six = if cleaned.len() == 8 {
        &cleaned[2..]
    } else if cleaned.len() == 6 {
        cleaned
    } else {
        return None;
    };
    u32::from_str_radix(six, 16).ok()
}

fn popover_card_shell(width: f32, theme: OfficeTheme) -> nsh_core::element::View {
    vibex_nsh_ui::popover_card_shell(width, theme.spatial)
}

fn popover_item_btn(label: &str, theme: OfficeTheme, on_press: impl Fn() + 'static) -> AnyElement {
    vibex_nsh_ui::popover_item_btn(label, theme.spatial, on_press)
}

struct ActiveDocxParaMeta {
    anchor: String,
    text: String,
    hyperlink: Option<String>,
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
                    text,
                    hyperlink,
                    heading_level,
                    bold,
                    italic,
                    underline,
                    strike,
                    ..
                } if anchor == target => Some(ActiveDocxParaMeta {
                    anchor: anchor.clone(),
                    text: text.clone(),
                    hyperlink: hyperlink.clone(),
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
                    text,
                    hyperlink,
                    heading_level,
                    bold,
                    italic,
                    underline,
                    strike,
                    ..
                } => Some(ActiveDocxParaMeta {
                    anchor: anchor.clone(),
                    text: text.clone(),
                    hyperlink: hyperlink.clone(),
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

fn resolve_column_filter_summary(
    vp: &OfficeSheetViewport,
    target_col: u32,
    locale: vibex_nsh_ui::NshLocale,
) -> OfficeColumnFilterSummary {
    if let Some(summary) = vp.active_column_filter.as_ref()
        && summary.col == target_col
    {
        return summary.clone();
    }
    let col_letter = crate::xlsx_grid::col_index_to_letters(target_col);
    let header_label = vp
        .cells
        .iter()
        .find(|c| c.row == 0 && c.col == target_col && !c.display_value.trim().is_empty())
        .map(|c| c.display_value.clone())
        .unwrap_or_else(|| {
            locale.tr_fmt(
                "Column {col}",
                "第 {col} 列",
                "第 {col} 欄",
                &[("col", col_letter.clone())],
            )
        });
    let hidden_set: HashSet<u32> = vp.hidden_rows.iter().copied().collect();
    let mut counts: BTreeMap<String, (u32, u32)> = BTreeMap::new();
    let data_end = vp.total_rows.saturating_sub(1).max(1);
    for cell in &vp.cells {
        if cell.col == target_col && cell.row >= 1 && cell.row <= data_end {
            let entry = counts.entry(cell.display_value.clone()).or_insert((0, 0));
            entry.0 += 1;
            if !hidden_set.contains(&cell.row) {
                entry.1 += 1;
            }
        }
    }
    let values = counts
        .into_iter()
        .map(
            |(value, (total_count, visible_count))| OfficeColumnFilterValue {
                value,
                total_count,
                visible_count,
            },
        )
        .collect();
    OfficeColumnFilterSummary {
        col: target_col,
        col_letter,
        header_label,
        header_row: 0,
        data_row_start: 1,
        data_row_end: data_end,
        values,
        truncated: false,
    }
}

fn resolve_checked_filter_set(
    draft: &Option<XlsxFilterCheckedDraft>,
    sheet_idx: usize,
    col: u32,
    doc_version: &str,
    summary: &OfficeColumnFilterSummary,
) -> HashSet<String> {
    if let Some(d) = draft
        && d.sheet_index == sheet_idx
        && d.col == col
        && d.doc_version == doc_version
    {
        return d.values.iter().cloned().collect();
    }
    let has_hidden = summary
        .values
        .iter()
        .any(|v| v.visible_count < v.total_count);
    if has_hidden {
        summary
            .values
            .iter()
            .filter(|v| v.visible_count > 0)
            .map(|v| v.value.clone())
            .collect()
    } else {
        summary.values.iter().map(|v| v.value.clone()).collect()
    }
}

fn render_xlsx_column_filter_popover(
    snap: &OfficeUiSnapshot,
    sheet_idx: usize,
    dock_popover: Signal<OfficeDockPopover>,
    filter_state: XlsxFilterPopoverState,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;
    let Some(vp) = snap.xlsx_viewport.as_ref() else {
        return view().into_element();
    };
    let total_cols = vp.total_cols.max(1);
    let target_col = filter_state
        .target_col
        .get()
        .min(total_cols.saturating_sub(1));
    let summary = resolve_column_filter_summary(vp, target_col, locale);
    let doc_ver = vp.doc_version.clone();
    let hidden_rows_cnt = vp.hidden_rows.len();

    let draft_now = filter_state.checked_draft.get();
    let checked_set =
        resolve_checked_filter_set(&draft_now, sheet_idx, target_col, &doc_ver, &summary);
    let query_lower = filter_state.search_draft.get().trim().to_lowercase();
    let blank_label = locale.tr("(Blanks)", "(空白)", "(空白)");

    let filtered_items: Vec<&OfficeColumnFilterValue> = summary
        .values
        .iter()
        .filter(|item| {
            if query_lower.is_empty() {
                true
            } else {
                let shown = if item.value.is_empty() {
                    blank_label
                } else {
                    item.value.as_str()
                };
                shown.to_lowercase().contains(&query_lower)
            }
        })
        .collect();

    let b_prev = Arc::clone(&bridge);
    let b_next = Arc::clone(&bridge);
    let header_bar = view()
        .w_full()
        .px(px(4.0))
        .pb(px(4.0))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(4.0))
        .child(pod_icon_btn_with_tip(
            icons::chevron_left(),
            locale.tr("Previous column", "切换到上一列", "切換到上一欄"),
            false,
            target_col == 0,
            theme,
            move || {
                if target_col > 0 {
                    let next_c = target_col - 1;
                    filter_state.target_col.set(next_c);
                    filter_state.search_draft.set(String::new());
                    b_prev.send(OfficeUiCommand::RequestColumnFilterOptions {
                        sheet_index: sheet_idx,
                        col: next_c,
                    });
                }
            },
        ))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_row()
                .items_center()
                .justify_center()
                .gap(px(5.0))
                .child(
                    text(summary.col_letter.clone())
                        .text_size(px(11.0))
                        .font_family(SharedString::from("monospace"))
                        .font_weight(FontWeight::BOLD)
                        .text_color(base.primary),
                )
                .child(
                    text(summary.header_label.clone())
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(base.fg)
                        .truncate(),
                ),
        )
        .child(pod_icon_btn_with_tip(
            icons::chevron_right(),
            locale.tr("Next column", "切换到下一列", "切換到下一欄"),
            false,
            target_col + 1 >= total_cols,
            theme,
            move || {
                if target_col + 1 < total_cols {
                    let next_c = target_col + 1;
                    filter_state.target_col.set(next_c);
                    filter_state.search_draft.set(String::new());
                    b_next.send(OfficeUiCommand::RequestColumnFilterOptions {
                        sheet_index: sheet_idx,
                        col: next_c,
                    });
                }
            },
        ));

    let search_box = view().w_full().px(px(4.0)).pb(px(4.0)).child(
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
            .gap(px(5.0))
            .child(
                svg(icons::search())
                    .size(px(12.0))
                    .flex_shrink_0()
                    .text_color(base.fg_muted),
            )
            .child(
                input()
                    .value(move || filter_state.search_draft.get())
                    .placeholder(locale.tr("Search values", "搜索当前列取值", "搜尋目前欄取值"))
                    .placeholder_color(base.fg_muted)
                    .caret_color(base.primary)
                    .text_size(px(11.5))
                    .text_color(base.fg)
                    .w_full()
                    .on_change(move |v: &str| filter_state.search_draft.set(v.to_owned()))
                    .on_key_press(move |k: &str| {
                        if k == "Escape" {
                            dock_popover.set(OfficeDockPopover::None);
                        }
                    }),
            ),
    );

    let matching_values_all: Vec<String> = filtered_items
        .iter()
        .map(|item| item.value.clone())
        .collect();
    let matching_values_clear = matching_values_all.clone();
    let summary_for_all = summary.clone();
    let summary_for_clear = summary.clone();
    let ver_for_all = doc_ver.clone();
    let ver_for_clear = doc_ver.clone();
    let has_search_query = !query_lower.is_empty();

    let checked_count = summary
        .values
        .iter()
        .filter(|v| checked_set.contains(&v.value))
        .count();
    let total_distinct = summary.values.len();

    let bulk_bar = view()
        .w_full()
        .px(px(6.0))
        .pb(px(4.0))
        .flex_row()
        .items_center()
        .justify_between()
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(
                    button()
                        .on_press(move || {
                            let cur = filter_state.checked_draft.get_untracked();
                            let mut set = if has_search_query {
                                resolve_checked_filter_set(
                                    &cur,
                                    sheet_idx,
                                    target_col,
                                    &ver_for_all,
                                    &summary_for_all,
                                )
                            } else {
                                HashSet::new()
                            };
                            for v in &matching_values_all {
                                set.insert(v.clone());
                            }
                            filter_state.checked_draft.set(Some(XlsxFilterCheckedDraft {
                                sheet_index: sheet_idx,
                                col: target_col,
                                doc_version: ver_for_all.clone(),
                                values: set.into_iter().collect(),
                            }));
                        })
                        .child(
                            text(locale.tr("Select all", "全选", "全選"))
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(base.primary),
                        ),
                )
                .child(
                    button()
                        .on_press(move || {
                            let next_vec = if has_search_query {
                                let cur = filter_state.checked_draft.get_untracked();
                                let mut set = resolve_checked_filter_set(
                                    &cur,
                                    sheet_idx,
                                    target_col,
                                    &ver_for_clear,
                                    &summary_for_clear,
                                );
                                for v in &matching_values_clear {
                                    set.remove(v);
                                }
                                set.into_iter().collect()
                            } else {
                                Vec::new()
                            };
                            filter_state.checked_draft.set(Some(XlsxFilterCheckedDraft {
                                sheet_index: sheet_idx,
                                col: target_col,
                                doc_version: ver_for_clear.clone(),
                                values: next_vec,
                            }));
                        })
                        .child(
                            text(locale.tr("Clear", "清空", "清空"))
                                .text_size(px(11.0))
                                .text_color(base.fg_secondary),
                        ),
                ),
        )
        .child(
            text(format!("{checked_count}/{total_distinct}"))
                .text_size(px(10.5))
                .tabular_nums()
                .font_family(SharedString::from("monospace"))
                .text_color(base.fg_muted),
        );

    let mut value_list = view().w_full().flex_col().gap(px(1.0));
    if filtered_items.is_empty() {
        value_list = value_list.child(
            view()
                .w_full()
                .py(px(16.0))
                .flex_row()
                .justify_center()
                .child(
                    text(locale.tr("No matching values", "无匹配取值", "無符合取值"))
                        .text_size(px(11.5))
                        .text_color(base.fg_muted),
                ),
        );
    } else {
        for item in filtered_items {
            let raw_val = item.value.clone();
            let is_checked = checked_set.contains(&raw_val);
            let display_label = if raw_val.is_empty() {
                blank_label.to_owned()
            } else {
                raw_val.clone()
            };
            let is_blank = raw_val.is_empty();
            let total_cnt = item.total_count;
            let summary_toggle = summary.clone();
            let ver_toggle = doc_ver.clone();

            let check_box = view()
                .size(px(14.0))
                .rounded(px(4.0))
                .flex_shrink_0()
                .bg(if is_checked {
                    base.primary
                } else {
                    base.canvas_bg
                })
                .border_1()
                .border_color(if is_checked {
                    base.primary
                } else {
                    base.input_border
                })
                .flex_row()
                .items_center()
                .justify_center()
                .child(if is_checked {
                    svg(icons::check())
                        .size(px(10.0))
                        .text_color(base.primary_fg)
                        .into_element()
                } else {
                    view().into_element()
                });

            let mut label_txt = text(display_label)
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(11.5))
                .text_color(if is_blank { base.fg_muted } else { base.fg })
                .truncate();
            if is_blank {
                label_txt = label_txt.italic();
            }

            value_list = value_list.child(
                button()
                    .on_press(move || {
                        let cur = filter_state.checked_draft.get_untracked();
                        let mut set = resolve_checked_filter_set(
                            &cur,
                            sheet_idx,
                            target_col,
                            &ver_toggle,
                            &summary_toggle,
                        );
                        if !set.remove(&raw_val) {
                            set.insert(raw_val.clone());
                        }
                        filter_state.checked_draft.set(Some(XlsxFilterCheckedDraft {
                            sheet_index: sheet_idx,
                            col: target_col,
                            doc_version: ver_toggle.clone(),
                            values: set.into_iter().collect(),
                        }));
                    })
                    .w_full()
                    .h(px(26.0))
                    .px(px(6.0))
                    .rounded(px(6.0))
                    .hover(move |s| s.bg(base.surface_hover))
                    .flex_row()
                    .items_center()
                    .gap(px(7.0))
                    .child(check_box)
                    .child(label_txt)
                    .child(
                        text(format!("{total_cnt}"))
                            .text_size(px(10.5))
                            .tabular_nums()
                            .text_color(base.fg_muted)
                            .flex_shrink_0(),
                    ),
            );
        }
    }

    let b_apply = Arc::clone(&bridge);
    let summary_apply = summary.clone();
    let ver_apply = doc_ver;
    let b_clear_col = Arc::clone(&bridge);

    let mut footer_row = view()
        .w_full()
        .pt(px(6.0))
        .px(px(4.0))
        .border_t_1()
        .border_color(base.divider_border)
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .child(
            button()
                .on_press(move || {
                    dock_popover.set(OfficeDockPopover::None);
                    filter_state.checked_draft.set(None);
                    b_clear_col.send(OfficeUiCommand::ApplyEdits(vec![
                        OfficeEditOperation::XlsxFilterColumnValues {
                            sheet_index: sheet_idx,
                            col: target_col,
                            range_a1: None,
                            allowed_values: None,
                        },
                    ]));
                })
                .h(px(26.0))
                .px(px(8.0))
                .rounded(px(7.0))
                .bg(theme.sub_well_bg)
                .hover(move |s| s.bg(base.surface_hover))
                .flex_row()
                .items_center()
                .child(
                    text(locale.tr("Clear col", "清除此列", "清除此欄"))
                        .text_size(px(11.0))
                        .text_color(base.fg_secondary),
                ),
        )
        .child(
            button()
                .on_press(move || {
                    let cur = filter_state.checked_draft.get_untracked();
                    let set = resolve_checked_filter_set(
                        &cur,
                        sheet_idx,
                        target_col,
                        &ver_apply,
                        &summary_apply,
                    );
                    let all_checked = !summary_apply.values.is_empty()
                        && summary_apply
                            .values
                            .iter()
                            .all(|item| set.contains(&item.value));
                    let allowed_values = if all_checked {
                        None
                    } else {
                        Some(set.into_iter().collect::<Vec<String>>())
                    };
                    dock_popover.set(OfficeDockPopover::None);
                    filter_state.checked_draft.set(None);
                    b_apply.send(OfficeUiCommand::ApplyEdits(vec![
                        OfficeEditOperation::XlsxFilterColumnValues {
                            sheet_index: sheet_idx,
                            col: target_col,
                            range_a1: None,
                            allowed_values,
                        },
                    ]));
                })
                .h(px(26.0))
                .px(px(11.0))
                .rounded(px(7.0))
                .bg(base.primary)
                .hover(move |s| s.bg(vibex_nsh_ui::with_alpha(base.primary, 0.90)))
                .flex_row()
                .items_center()
                .child(
                    text(locale.tr("Apply filter", "应用筛选", "套用篩選"))
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(base.primary_fg),
                ),
        );

    if hidden_rows_cnt > 0 {
        let b_show_all = bridge;
        footer_row = footer_row.child(
            button()
                .on_press(move || {
                    dock_popover.set(OfficeDockPopover::None);
                    filter_state.checked_draft.set(None);
                    b_show_all.send(OfficeUiCommand::ApplyEdits(vec![
                        OfficeEditOperation::XlsxSetRowsHidden {
                            sheet_index: sheet_idx,
                            range_a1: None,
                            hidden: false,
                        },
                    ]));
                })
                .h(px(26.0))
                .px(px(8.0))
                .rounded(px(7.0))
                .bg(theme.sub_well_bg)
                .hover(move |s| s.bg(base.surface_hover))
                .flex_row()
                .items_center()
                .child(
                    text(locale.tr("Show all", "显示全部", "顯示全部"))
                        .text_size(px(11.0))
                        .text_color(base.primary),
                ),
        );
    }

    let mut card = popover_card_shell(284.0, theme)
        .child(header_bar)
        .child(search_box)
        .child(bulk_bar)
        .child(
            view()
                .w_full()
                .border_t_1()
                .border_color(base.divider_border)
                .pt(px(3.0))
                .child(scroll().w_full().max_h(px(210.0)).child(value_list)),
        );

    if summary.truncated {
        card = card.child(
            view().w_full().px(px(6.0)).pt(px(2.0)).child(
                text(locale.tr(
                    "Showing first 200 distinct values",
                    "仅展示前 200 个不重复取值",
                    "僅顯示前 200 個不重複取值",
                ))
                .text_size(px(10.0))
                .text_color(base.fg_muted),
            ),
        );
    }

    card.child(footer_row).into_element()
}
