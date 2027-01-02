//! Cross-platform Native Shell (`nsh`) Spatial Office Workbench (`vibex-office-ui`).
//!
//! # Architectural Invariants
//! - `#![forbid(unsafe_code)]` with zero `gpui`, `nsh-platform-gpui`,
//!   `vibex-office`, or `vibex-desktop-runtime` dependencies so the exact same
//!   views mount inside Desktop (`apps/desktop`) and Native Mobile (`apps/mobile`).
//! - O(1) pointer-equality `PtrEqArc` snapshots across [`OfficeBridge`].
//! - **Persistent stage tree mounting**: `Scroll` hosts (DOCX / PPTX / Metafile)
//!   and `DataTable` (XLSX) stay mounted across `OfficeUiSnapshot` updates via
//!   structural [`StageMountKey`] memoization, guaranteeing zero scroll resets,
//!   zero focus loss, and zero full-screen flashes on selection or edits.
//! - Concentric floating-island spatial layout (`Left Structural Island`,
//!   `Top 3-Mode Header`, `Right Review Stream Island`, and `Bottom Concentric
//!   Floating Capsules`) with semantic tokens across all 36 light/dark themes,
//!   zero trailing ellipses (`…`) on commands, and LIFO `Escape` dismissal.

#![forbid(unsafe_code)]

pub mod bridge;
pub mod diff_view;
pub mod docx_stage;
pub mod metafile_stage;
pub mod navigator;
pub mod overlays;
pub mod pptx_stage;
pub mod review_drawer;
pub mod status_bar;
pub mod theme;
pub mod toolbar;
pub mod xlsx_grid;

use std::sync::Arc;

use futures_util::StreamExt as _;
use nsh_core::prelude::*;
use vibex_core::{
    OfficeCreateKind, OfficeDocumentSnapshot, OfficeEditOperation, OfficeEngineFamily,
    OfficeFormatSummary,
};
use vibex_nsh_ui::{bottom_sheet_drawer, empty_state, icons, primary_btn, secondary_btn};

pub use crate::bridge::{
    OFFICE_FAST_CANVAS_COMPONENT, OfficeActiveSelection, OfficeBridge, OfficeContentPhase,
    OfficeDocxViewLayout, OfficeGitDiffTab, OfficeInteractionMode, OfficeMetafileBackdrop,
    OfficePptxViewLayout, OfficePreparedMetafile, OfficePreparedProposalDiff,
    OfficeRenderedPageEntry, OfficeReviewFilter, OfficeReviewNote, OfficeSurfaceMode,
    OfficeUiCommand, OfficeUiSnapshot, PtrEqArc, compute_viewport_selection_stats,
    parse_a1_cell_zero_based, parse_a1_range_zero_based,
};
pub use crate::pptx_stage::{PresentationScaleMode, PresentationSlideLayout};
pub use crate::status_bar::OfficeDockPopover;
pub use crate::theme::{
    COMPACT_BREAKPOINT_PX, FLOATING_BOTTOM_CLEARANCE_PX, FLOATING_EDGE_INSET_PX,
    FORMULA_BAR_HEIGHT_PX, NAVIGATOR_WIDTH_PX, OfficeTheme, REVIEW_DRAWER_WIDTH_PX,
    STATUS_BAR_HEIGHT_PX, TOOLBAR_HEIGHT_PX,
};
pub use crate::xlsx_grid::map_anchor_to_table_selection;

use crate::{
    diff_view::render_git_diff_stage,
    docx_stage::{render_persistent_docx_flow_stage, render_persistent_docx_pages_stage},
    metafile_stage::render_persistent_metafile_stage,
    navigator::render_navigator,
    overlays::{
        render_edit_refusal_banner, render_external_conflict_banner, render_find_bar,
        render_floating_ai_popover, render_floating_note_popover, render_font_substitution_popover,
        render_more_menu_overlay, render_place_jump_popover,
    },
    pptx_stage::{
        PRESENTATION_ZOOM_STEP_PCT, compute_presentation_slide_layout, extract_shape_id,
        next_visible_presentation_slide, render_persistent_pptx_presentation_stage,
        render_persistent_pptx_single_stage, render_persistent_pptx_wall_stage,
        step_presentation_scale,
    },
    review_drawer::render_review_drawer,
    status_bar::{
        DocxAuthorToolPopoverState, PptxAuthorToolPopoverState, XlsxDataToolPopoverState,
        XlsxFilterCheckedDraft, XlsxFilterPopoverState, XlsxHyperlinkPopoverState,
        active_xlsx_range_a1, render_bottom_floating_dock, render_dock_popover_overlay,
    },
    toolbar::render_toolbar,
    xlsx_grid::{PendingXlsxCut, render_persistent_xlsx_stage},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StageMountKey {
    GitDiff,
    Empty,
    Loading,
    Closed,
    Error,
    DocxFlow,
    DocxPrintPages,
    Xlsx,
    PptxSingleSlide,
    PptxSlideWall,
    PptxPresentation,
    Metafile,
    Unsupported,
}

impl StageMountKey {
    fn from_snapshot(snap: &OfficeUiSnapshot) -> Self {
        if snap.mode == OfficeSurfaceMode::GitDiff {
            return Self::GitDiff;
        }
        match &snap.phase {
            OfficeContentPhase::Empty => Self::Empty,
            OfficeContentPhase::Loading => Self::Loading,
            OfficeContentPhase::Closed => Self::Closed,
            OfficeContentPhase::Error { .. } => Self::Error,
            OfficeContentPhase::Ready => {
                let Some(doc) = snap.document.as_ref() else {
                    return Self::Empty;
                };
                if matches!(
                    doc.engine,
                    OfficeEngineFamily::VsdxReserved | OfficeEngineFamily::LegacyUnsupported
                ) || matches!(doc.summary, OfficeFormatSummary::Unsupported(_))
                {
                    return Self::Unsupported;
                }
                match doc.engine {
                    OfficeEngineFamily::Docx => match snap.docx_layout {
                        OfficeDocxViewLayout::AdaptiveFlow => Self::DocxFlow,
                        OfficeDocxViewLayout::PrintPages => Self::DocxPrintPages,
                    },
                    OfficeEngineFamily::Xlsx | OfficeEngineFamily::OdsReadOnly => Self::Xlsx,
                    OfficeEngineFamily::Pptx => match snap.pptx_layout {
                        OfficePptxViewLayout::SingleSlide => Self::PptxSingleSlide,
                        OfficePptxViewLayout::SlideWall => Self::PptxSlideWall,
                        OfficePptxViewLayout::Presentation => Self::PptxPresentation,
                    },
                    OfficeEngineFamily::Metafile => Self::Metafile,
                    OfficeEngineFamily::VsdxReserved | OfficeEngineFamily::LegacyUnsupported => {
                        Self::Unsupported
                    }
                }
            }
        }
    }
}

fn extract_clipboard_text_from_selection(snap: &OfficeUiSnapshot) -> Option<String> {
    let sel = snap.selection.as_ref()?;
    if let Some(doc) = snap.document.as_ref()
        && matches!(
            doc.engine,
            OfficeEngineFamily::Xlsx | OfficeEngineFamily::OdsReadOnly
        )
        && let Some(vp) = snap.xlsx_viewport.as_ref()
        && let Some((r1, c1, r2, c2)) = parse_a1_range_zero_based(&sel.anchor)
    {
        if r1 == r2 && c1 == c2 {
            return vp
                .cells
                .iter()
                .find(|cell| cell.row == r1 && cell.col == c1)
                .map(|cell| {
                    if !cell.display_value.is_empty() {
                        cell.display_value.clone()
                    } else {
                        cell.raw_input.clone()
                    }
                })
                .or_else(|| sel.formula_or_raw.clone());
        }
        let mut lines = Vec::with_capacity((r2 - r1 + 1).min(512) as usize);
        for r in r1..=r2.min(r1 + 511) {
            let mut cols = Vec::with_capacity((c2 - c1 + 1).min(128) as usize);
            for c in c1..=c2.min(c1 + 127) {
                let val = vp
                    .cells
                    .iter()
                    .find(|cell| cell.row == r && cell.col == c)
                    .map(|cell| cell.display_value.as_str())
                    .unwrap_or("");
                cols.push(val);
            }
            lines.push(cols.join("\t"));
        }
        return Some(lines.join("\n"));
    }
    sel.formula_or_raw
        .clone()
        .filter(|t| !t.is_empty())
        .or_else(|| (!sel.label.is_empty()).then(|| sel.label.clone()))
}

fn use_office_bridge() -> (Arc<OfficeBridge>, Signal<Arc<OfficeUiSnapshot>>) {
    vibex_nsh_ui::use_bridge_snapshot()
}

/// Root NSH component mounted inside Desktop `CodeWorkbench` Office tabs,
/// Git Office Semantic Diff tabs, and `Bot Live Stage`.
#[component]
pub fn OfficeWorkbenchRoot() -> impl IntoElement {
    let (bridge, snapshot) = use_office_bridge();
    mount_office_workbench_tree(bridge, snapshot)
}

/// Mounts the exact same reactive Office workbench directly from an explicit
/// [`OfficeBridge`] handle (used by Native Mobile screens inside an existing
/// NSH application tree without requiring a separate `EngineContext`).
pub fn render_office_workbench_with_bridge(bridge: Arc<OfficeBridge>) -> AnyElement {
    let snapshot = signal(bridge.latest_snapshot());
    let mut rx = bridge.subscribe_snapshots();
    spawn(async move {
        while let Some(mut next) = rx.next().await {
            while let Ok(newer) = rx.try_recv() {
                next = newer;
            }
            snapshot.set(next);
        }
    });
    mount_office_workbench_tree(bridge, snapshot).into_element()
}

fn mount_office_workbench_tree(
    bridge: Arc<OfficeBridge>,
    snapshot: Signal<Arc<OfficeUiSnapshot>>,
) -> impl IntoElement {
    let place_open = signal(false);
    let more_open = signal(false);
    let font_popover_open = signal(false);
    let dock_popover = signal(OfficeDockPopover::None);
    let conditional_threshold_draft = signal("0".to_owned());
    let filter_popover_state = XlsxFilterPopoverState {
        search_draft: signal(String::new()),
        target_col: signal(0_u32),
        checked_draft: signal(None::<XlsxFilterCheckedDraft>),
    };
    let hyperlink_popover_state = XlsxHyperlinkPopoverState {
        url_draft: signal(String::new()),
        label_draft: signal(String::new()),
    };
    let data_tool_state = XlsxDataToolPopoverState {
        comment_draft: signal(String::new()),
        validation_options_draft: signal(String::new()),
        split_delimiter_draft: signal(",".to_owned()),
        split_merge_consecutive: signal(false),
        sort_has_header: signal(true),
        sort_col_1: signal(0_u32),
        sort_asc_1: signal(true),
        sort_col_2: signal(None::<u32>),
        sort_asc_2: signal(true),
        chart_kind: signal(SharedString::from("column")),
        chart_title_draft: signal(String::new()),
    };
    let docx_tool_state = DocxAuthorToolPopoverState {
        image_path_draft: signal(String::new()),
        image_alt_draft: signal(String::new()),
        image_width_pt: signal(260_u16),
        hyperlink_url_draft: signal(String::new()),
        hyperlink_label_draft: signal(String::new()),
        footnote_is_endnote: signal(false),
        footnote_text_draft: signal(String::new()),
        header_text_draft: signal(String::new()),
        footer_text_draft: signal(String::new()),
        footer_page_numbers: signal(true),
        table_style_target: signal(None::<(String, usize, usize)>),
        table_style_scope: signal(SharedString::from("cell")),
    };
    let pptx_tool_state = PptxAuthorToolPopoverState {
        image_path_draft: signal(String::new()),
        image_width_pt: signal(360_u16),
        table_rows: signal(3_usize),
        table_cols: signal(3_usize),
    };
    let pptx_multi_select = signal(Vec::<String>::new());
    let format_painter_source = signal(None::<(usize, String)>);
    let present_elapsed_secs = signal(0_u64);
    let present_notes_open = signal(false);
    let present_scale_mode = signal(PresentationScaleMode::Fit);
    let ai_popover_open = signal(false);
    let ai_prompt_draft = signal(String::new());
    let note_popover_open = signal(false);
    let note_draft = signal(String::new());

    let inline_edit_open = signal(false);
    let inline_edit_draft = signal(String::new());
    let name_box_editing = signal(false);
    let name_box_draft = signal(String::new());
    let formula_editing = signal(false);
    let formula_draft = signal(String::new());
    let pending_xlsx_cut = signal(None::<PendingXlsxCut>);
    let replace_open = signal(false);
    let replace_draft = signal(String::new());
    let notes_editing = signal(false);
    let notes_draft = signal(String::new());
    let sheet_renaming = signal(None::<usize>);
    let sheet_rename_draft = signal(String::new());
    let viewport_size = signal((1180.0_f32, 760.0_f32));
    let pinch_zoom_accum = signal(0.0_f32);

    let place_anchor = element_ref();
    let more_anchor = element_ref();
    let font_anchor = element_ref();

    let effective_snap = computed(move || {
        let raw = snapshot.get();
        let force_compact = viewport_size.get().0 < COMPACT_BREAKPOINT_PX;
        if force_compact && !raw.compact_mode {
            let mut cloned = (*raw).clone();
            cloned.compact_mode = true;
            Arc::new(cloned)
        } else {
            raw
        }
    });

    let stage_key = computed(move || StageMountKey::from_snapshot(&effective_snap.get()));

    {
        let last_doc_session = std::rc::Rc::new(std::cell::RefCell::new(None));
        let last_slide_idx = std::rc::Rc::new(std::cell::RefCell::new(0usize));
        effect(move || {
            let (sid, active_slide) = effective_snap.with(|s| {
                (
                    s.document.as_ref().map(|d| d.session_id.clone()),
                    s.active_page_or_slide,
                )
            });
            let mut prev = last_doc_session.borrow_mut();
            let mut prev_slide = last_slide_idx.borrow_mut();
            if *prev != sid {
                *prev = sid;
                *prev_slide = active_slide;
                pending_xlsx_cut.set(None);
                format_painter_source.set(None);
                pptx_multi_select.set(Vec::new());
            } else if *prev_slide != active_slide {
                *prev_slide = active_slide;
                pptx_multi_select.set(Vec::new());
            }
        });
    }

    // Live Presentation Timer: runs at 1 Hz only while in `PptxPresentation` mode.
    {
        effect(move || {
            if stage_key.get() == StageMountKey::PptxPresentation {
                present_elapsed_secs.set(0);
                present_scale_mode.set(PresentationScaleMode::Fit);
                drop(set_interval(std::time::Duration::from_secs(1), move || {
                    present_elapsed_secs.update(|secs| *secs = secs.saturating_add(1));
                }));
            } else {
                present_notes_open.set(false);
            }
        });
    }

    let any_text_editor_active = move || {
        inline_edit_open.get_untracked()
            || formula_editing.get_untracked()
            || name_box_editing.get_untracked()
            || notes_editing.get_untracked()
            || sheet_renaming.get_untracked().is_some()
            || ai_popover_open.get_untracked()
            || note_popover_open.get_untracked()
            || matches!(
                dock_popover.get_untracked(),
                OfficeDockPopover::XlsxConditionalFormatting
                    | OfficeDockPopover::XlsxColumnFilter
                    | OfficeDockPopover::XlsxHyperlink
                    | OfficeDockPopover::XlsxSplitColumns
                    | OfficeDockPopover::XlsxComment
                    | OfficeDockPopover::XlsxDataValidation
                    | OfficeDockPopover::XlsxInsertChart
                    | OfficeDockPopover::DocxInsertImage
                    | OfficeDockPopover::DocxHyperlink
                    | OfficeDockPopover::DocxFootnote
                    | OfficeDockPopover::DocxPageSetup
                    | OfficeDockPopover::PptxInsertImage
                    | OfficeDockPopover::PptxInsertTable
            )
    };

    // Standard desktop keyboard shortcuts.
    {
        let b = Arc::clone(&bridge);
        on_key("mod+s", move |_| b.send(OfficeUiCommand::Save));
    }
    {
        let b = Arc::clone(&bridge);
        on_key("mod+z", move |_| {
            pending_xlsx_cut.set(None);
            b.send(OfficeUiCommand::Undo);
        });
    }
    {
        let b = Arc::clone(&bridge);
        on_key("shift+mod+z", move |_| {
            pending_xlsx_cut.set(None);
            b.send(OfficeUiCommand::Redo);
        });
    }
    for redo_key in ["ctrl+y", "mod+y"] {
        let b = Arc::clone(&bridge);
        on_key(redo_key, move |_| {
            if !any_text_editor_active() {
                pending_xlsx_cut.set(None);
                b.send(OfficeUiCommand::Redo);
            }
        });
    }
    {
        on_key_with(
            "mod+c",
            KeyOptions {
                when: nsh_core::keymap::When::NotEditing,
                repeat: false,
                ..KeyOptions::default()
            },
            move |_| {
                if any_text_editor_active() {
                    return;
                }
                pending_xlsx_cut.set(None);
                if let Some(copied) =
                    snapshot.with_untracked(|s| extract_clipboard_text_from_selection(s))
                    && !copied.is_empty()
                {
                    spawn(async move {
                        let _ = set_clipboard_text(&copied).await;
                    });
                }
            },
        );
    }
    {
        on_key_with(
            "mod+x",
            KeyOptions {
                when: nsh_core::keymap::When::NotEditing,
                repeat: false,
                ..KeyOptions::default()
            },
            move |_| {
                if any_text_editor_active() || snapshot.with_untracked(|s| s.find_open) {
                    return;
                }
                let staged_cut = snapshot.with_untracked(|s| {
                    let doc = s.document.as_ref()?;
                    if doc.engine != OfficeEngineFamily::Xlsx
                        || !doc.access_mode.allows_in_place_save()
                        || s.effective_interaction_mode() != OfficeInteractionMode::Edit
                    {
                        return None;
                    }
                    let sel = s.selection.as_ref()?;
                    let bounds = parse_a1_range_zero_based(&sel.anchor)?;
                    let range_a1 = active_xlsx_range_a1(s);
                    let sheet_index = s.active_sheet_index;
                    let sheet_name = s
                        .xlsx_viewport
                        .as_ref()
                        .map(|v| v.sheet_name.clone())
                        .or_else(|| match &doc.summary {
                            OfficeFormatSummary::Xlsx(x) => {
                                x.sheets.get(sheet_index).map(|sh| sh.name.clone())
                            }
                            _ => None,
                        })
                        .unwrap_or_else(|| "Sheet1".to_owned());
                    let clipboard_text =
                        extract_clipboard_text_from_selection(s).unwrap_or_default();
                    Some(PendingXlsxCut {
                        session_id: Some(doc.session_id.clone()),
                        sheet_index,
                        sheet_name,
                        range_a1,
                        bounds,
                        clipboard_text,
                    })
                });
                if let Some(cut) = staged_cut {
                    let copied = cut.clipboard_text.clone();
                    pending_xlsx_cut.set(Some(cut));
                    spawn(async move {
                        let _ = set_clipboard_text(&copied).await;
                    });
                }
            },
        );
    }
    {
        let b = Arc::clone(&bridge);
        on_key_with(
            "mod+v",
            KeyOptions {
                when: nsh_core::keymap::When::NotEditing,
                repeat: false,
                ..KeyOptions::default()
            },
            move |_| {
                if any_text_editor_active() || snapshot.with_untracked(|s| s.find_open) {
                    return;
                }
                let can_paste_xlsx = snapshot.with_untracked(|s| {
                    s.document.as_ref().is_some_and(|d| {
                        d.engine == OfficeEngineFamily::Xlsx && d.access_mode.allows_in_place_save()
                    }) && s.effective_interaction_mode() == OfficeInteractionMode::Edit
                });
                if !can_paste_xlsx {
                    return;
                }
                let active_cut = pending_xlsx_cut.get_untracked();
                let b_paste = Arc::clone(&b);
                spawn(async move {
                    let raw = clipboard_text().await;

                    // 1. Excel-style deferred Cut & Move (`Ctrl/Cmd+X` -> `Ctrl/Cmd+V`):
                    //    executes an atomic `XlsxMoveRange` (clearing the vacated source range,
                    //    preserving formatting, rewriting dependent formulas on the same sheet,
                    //    and undoing in 1 step) if the clipboard still holds our cut payload.
                    if let Some(cut) = active_cut {
                        let cut_move = snapshot.with_untracked(|s| {
                            let doc = s.document.as_ref()?;
                            if doc.engine != OfficeEngineFamily::Xlsx
                                || !doc.access_mode.allows_in_place_save()
                                || s.effective_interaction_mode() != OfficeInteractionMode::Edit
                            {
                                return None;
                            }
                            if cut.session_id.as_ref() != Some(&doc.session_id)
                                || raw != cut.clipboard_text
                            {
                                return None;
                            }
                            let target_sheet_index = s.active_sheet_index;
                            let target_sheet_name = s
                                .xlsx_viewport
                                .as_ref()
                                .map(|v| v.sheet_name.clone())
                                .or_else(|| match &doc.summary {
                                    OfficeFormatSummary::Xlsx(x) => {
                                        x.sheets.get(target_sheet_index).map(|sh| sh.name.clone())
                                    }
                                    _ => None,
                                })
                                .unwrap_or_else(|| "Sheet1".to_owned());
                            let sel_anchor = s.selection.as_ref().map(|sel| sel.anchor.as_str());
                            let mv = crate::xlsx_grid::plan_xlsx_cut_move_target(
                                sel_anchor, cut.bounds,
                            )?;
                            let (r1, c1, _r2, _c2) = mv.bounds;
                            let viewport_shift = s.xlsx_viewport.as_ref().and_then(|vp| {
                                if r1 < vp.row_start || c1 < vp.col_start {
                                    Some((
                                        r1.min(vp.row_start),
                                        c1.min(vp.col_start),
                                        vp.row_count,
                                        vp.col_count,
                                    ))
                                } else {
                                    None
                                }
                            });
                            Some((target_sheet_index, target_sheet_name, mv, viewport_shift))
                        });

                        pending_xlsx_cut.set(None);
                        if let Some((target_sheet_index, target_sheet_name, mv, viewport_shift)) =
                            cut_move
                        {
                            let anchor = format!("{target_sheet_name}!{}", mv.target_range_a1);
                            b_paste.send(OfficeUiCommand::SelectAnchor {
                                anchor,
                                label: mv.target_range_a1,
                                formula_or_raw: None,
                                editable: true,
                            });
                            if let Some((r_start, c_start, r_count, c_count)) = viewport_shift {
                                b_paste.send(OfficeUiCommand::SheetViewportChanged {
                                    sheet_index: target_sheet_index,
                                    row_start: r_start,
                                    col_start: c_start,
                                    row_count: r_count,
                                    col_count: c_count,
                                });
                            }
                            b_paste.send(OfficeUiCommand::ApplyEdits(vec![
                                OfficeEditOperation::XlsxMoveRange {
                                    source_sheet_index: cut.sheet_index,
                                    source_range_a1: cut.range_a1,
                                    target_sheet_index,
                                    target_cell_a1: mv.target_cell_a1,
                                },
                            ]));
                            return;
                        }
                    }

                    // 2. Standard tabular / TSV / Markdown pipe-table paste:
                    let Some(matrix) = crate::xlsx_grid::parse_clipboard_tabular_matrix(&raw)
                    else {
                        return;
                    };
                    let planned = snapshot.with_untracked(|s| {
                        let doc = s.document.as_ref()?;
                        if doc.engine != OfficeEngineFamily::Xlsx
                            || !doc.access_mode.allows_in_place_save()
                            || s.effective_interaction_mode() != OfficeInteractionMode::Edit
                        {
                            return None;
                        }
                        let sheet_index = s.active_sheet_index;
                        let sheet_name = s
                            .xlsx_viewport
                            .as_ref()
                            .map(|v| v.sheet_name.clone())
                            .or_else(|| match &doc.summary {
                                OfficeFormatSummary::Xlsx(x) => {
                                    x.sheets.get(sheet_index).map(|sh| sh.name.clone())
                                }
                                _ => None,
                            })
                            .unwrap_or_else(|| "Sheet1".to_owned());
                        let sel_anchor = s.selection.as_ref().map(|sel| sel.anchor.as_str());
                        let crate::xlsx_grid::PlannedXlsxPaste {
                            range_a1,
                            inputs: final_matrix,
                            bounds: (r1, c1, _r2, _c2),
                        } = crate::xlsx_grid::plan_xlsx_paste_target(sel_anchor, matrix)?;
                        let top_left_raw =
                            final_matrix.first().and_then(|row| row.first()).cloned();
                        let viewport_shift = s.xlsx_viewport.as_ref().and_then(|vp| {
                            if r1 < vp.row_start || c1 < vp.col_start {
                                Some((
                                    r1.min(vp.row_start),
                                    c1.min(vp.col_start),
                                    vp.row_count,
                                    vp.col_count,
                                ))
                            } else {
                                None
                            }
                        });
                        Some((
                            sheet_index,
                            sheet_name,
                            range_a1,
                            final_matrix,
                            top_left_raw,
                            viewport_shift,
                        ))
                    });
                    let Some((
                        sheet_index,
                        sheet_name,
                        range_a1,
                        final_matrix,
                        top_left_raw,
                        viewport_shift,
                    )) = planned
                    else {
                        return;
                    };
                    let anchor = format!("{sheet_name}!{range_a1}");
                    b_paste.send(OfficeUiCommand::SelectAnchor {
                        anchor,
                        label: range_a1.clone(),
                        formula_or_raw: top_left_raw,
                        editable: true,
                    });
                    if let Some((r_start, c_start, r_count, c_count)) = viewport_shift {
                        b_paste.send(OfficeUiCommand::SheetViewportChanged {
                            sheet_index,
                            row_start: r_start,
                            col_start: c_start,
                            row_count: r_count,
                            col_count: c_count,
                        });
                    }
                    b_paste.send(OfficeUiCommand::ApplyEdits(vec![
                        OfficeEditOperation::XlsxSetRangeInputs {
                            sheet_index,
                            range_a1,
                            inputs: final_matrix,
                        },
                    ]));
                });
            },
        );
    }
    // `Shift+Mod+V`: Excel Paste Values Only (`XlsxSetRangeValues`).
    {
        let b = Arc::clone(&bridge);
        on_key_with(
            "shift+mod+v",
            KeyOptions {
                when: nsh_core::keymap::When::NotEditing,
                repeat: false,
                ..KeyOptions::default()
            },
            move |_| {
                if any_text_editor_active() || snapshot.with_untracked(|s| s.find_open) {
                    return;
                }
                let can_paste_xlsx = snapshot.with_untracked(|s| {
                    s.document.as_ref().is_some_and(|d| {
                        d.engine == OfficeEngineFamily::Xlsx && d.access_mode.allows_in_place_save()
                    }) && s.effective_interaction_mode() == OfficeInteractionMode::Edit
                });
                if !can_paste_xlsx {
                    return;
                }
                let b_paste = Arc::clone(&b);
                spawn(async move {
                    let raw = clipboard_text().await;
                    let Some(matrix) = crate::xlsx_grid::parse_clipboard_tabular_matrix(&raw)
                    else {
                        return;
                    };
                    let planned = snapshot.with_untracked(|s| {
                        let sheet_index = s.active_sheet_index;
                        let sel_anchor = s.selection.as_ref().map(|sel| sel.anchor.as_str());
                        let p = crate::xlsx_grid::plan_xlsx_paste_target(sel_anchor, matrix)?;
                        Some((sheet_index, p.range_a1, p.inputs))
                    });
                    if let Some((sheet_index, range_a1, values)) = planned {
                        b_paste.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::XlsxSetRangeValues {
                                sheet_index,
                                range_a1,
                                values,
                            },
                        ]));
                    }
                });
            },
        );
    }
    // `F5` (from beginning) and `Shift+F5` (from current slide): PPTX Presentation Mode.
    for (pres_key, from_start) in [("f5", true), ("shift+f5", false)] {
        let b = Arc::clone(&bridge);
        on_key_with(
            pres_key,
            KeyOptions {
                when: nsh_core::keymap::When::NotEditing,
                repeat: false,
                ..KeyOptions::default()
            },
            move |_| {
                if any_text_editor_active() {
                    return;
                }
                let is_pptx = snapshot.with_untracked(|s| {
                    s.document
                        .as_ref()
                        .is_some_and(|d| d.engine == OfficeEngineFamily::Pptx)
                });
                if is_pptx {
                    if from_start {
                        b.send(OfficeUiCommand::SelectPageOrSlide(0));
                    }
                    b.send(OfficeUiCommand::SetPptxLayout(
                        OfficePptxViewLayout::Presentation,
                    ));
                }
            },
        );
    }
    {
        let b = Arc::clone(&bridge);
        on_key("mod+f", move |_| {
            let currently_open = snapshot.with_untracked(|s| s.find_open);
            if currently_open {
                replace_open.set(false);
            }
            b.send(OfficeUiCommand::SetFindOpen(!currently_open));
        });
    }
    for replace_key in ["ctrl+h", "alt+mod+f"] {
        let b = Arc::clone(&bridge);
        on_key(replace_key, move |_| {
            replace_open.set(true);
            b.send(OfficeUiCommand::SetFindOpen(true));
        });
    }
    // Cross-suite typography shortcuts (`Mod+B` Bold, `Mod+I` Italic, `Mod+U` Underline)
    // across XLSX cells/ranges, DOCX paragraphs, and PPTX shapes.
    for (fmt_key, mark_kind) in [("mod+b", 0u8), ("mod+i", 1u8), ("mod+u", 2u8)] {
        let b = Arc::clone(&bridge);
        on_key_with(
            fmt_key,
            KeyOptions {
                when: nsh_core::keymap::When::NotEditing,
                repeat: false,
                ..KeyOptions::default()
            },
            move |_| {
                if any_text_editor_active() || snapshot.with_untracked(|s| s.find_open) {
                    return;
                }
                let op = snapshot.with_untracked(|s| {
                    let doc = s.document.as_ref()?;
                    if !doc.access_mode.allows_in_place_save()
                        || s.effective_interaction_mode() != OfficeInteractionMode::Edit
                    {
                        return None;
                    }
                    match doc.engine {
                        OfficeEngineFamily::Xlsx => {
                            let range_a1 = active_xlsx_range_a1(s);
                            let (r1, c1, _, _) = s
                                .selection
                                .as_ref()
                                .and_then(|sel| parse_a1_range_zero_based(&sel.anchor))
                                .unwrap_or((0, 0, 0, 0));
                            let cur_cell = s.xlsx_viewport.as_ref().and_then(|vp| {
                                vp.cells.iter().find(|c| c.row == r1 && c.col == c1)
                            });
                            let cur_bold = cur_cell.is_some_and(|c| c.bold);
                            let cur_italic = cur_cell.is_some_and(|c| c.italic);
                            let cur_underline = cur_cell.is_some_and(|c| c.underline);
                            Some(OfficeEditOperation::XlsxPatchRangeStyle {
                                sheet_index: s.active_sheet_index,
                                range_a1,
                                bold: (mark_kind == 0).then_some(!cur_bold),
                                italic: (mark_kind == 1).then_some(!cur_italic),
                                underline: (mark_kind == 2).then_some(!cur_underline),
                                strikethrough: None,
                                font_size_pt: None,
                                text_color: None,
                                fill_color: None,
                                border_preset: None,
                                horizontal_align: None,
                                vertical_align: None,
                                wrap_text: None,
                                clear_formatting: false,
                            })
                        }
                        OfficeEngineFamily::Docx => {
                            let sel_anchor = s
                                .selection
                                .as_ref()
                                .map(|sel| sel.anchor.as_str())
                                .unwrap_or("p0");
                            let para_block = s.outline.as_ref().and_then(|o| {
                                o.docx_blocks.iter().find_map(|blk| match blk {
                                    vibex_core::OfficeDocxFlowBlock::Paragraph {
                                        anchor,
                                        bold,
                                        italic,
                                        underline,
                                        ..
                                    } if anchor == sel_anchor => {
                                        Some((anchor.clone(), *bold, *italic, *underline))
                                    }
                                    _ => None,
                                })
                            });
                            let (anchor, cur_b, cur_i, cur_u) = para_block
                                .unwrap_or_else(|| (sel_anchor.to_owned(), false, false, false));
                            Some(OfficeEditOperation::DocxFormatParagraph {
                                anchor,
                                bold: (mark_kind == 0).then_some(!cur_b),
                                italic: (mark_kind == 1).then_some(!cur_i),
                                underline: (mark_kind == 2).then_some(!cur_u),
                                strike: None,
                                alignment: None,
                                text_color: None,
                                highlight_color: None,
                                font_size_pt: None,
                                line_spacing_pct: None,
                                indent_delta: None,
                                clear_formatting: false,
                            })
                        }
                        OfficeEngineFamily::Pptx => {
                            let sel = s.selection.as_ref()?;
                            let shape_id = extract_shape_id(&sel.anchor)?;
                            let hit = s
                                .rendered_pages
                                .iter()
                                .find(|p| p.index == s.active_page_or_slide)
                                .and_then(|p| {
                                    p.interactive_boxes.iter().find(|h| h.anchor == sel.anchor)
                                });
                            let cur_b = hit.is_some_and(|h| h.bold);
                            let cur_i = hit.is_some_and(|h| h.italic);
                            Some(OfficeEditOperation::PptxPatchShapeStyle {
                                slide_index: s.active_page_or_slide,
                                shape_id,
                                font_size_pt: None,
                                bold: (mark_kind == 0).then_some(!cur_b),
                                italic: (mark_kind == 1).then_some(!cur_i),
                                underline: (mark_kind == 2).then_some(true),
                                text_color: None,
                                fill_color: None,
                                alignment: None,
                                stroke_color: None,
                                stroke_width_pt: None,
                                rotation_deg: None,
                                fill_opacity_pct: None,
                                bullet: None,
                                line_spacing_pct: None,
                            })
                        }
                        _ => None,
                    }
                });
                if let Some(op) = op {
                    b.send(OfficeUiCommand::ApplyEdits(vec![op]));
                }
            },
        );
    }
    // `Mod+D`: Excel Fill Down (`XlsxFillRange`), or PowerPoint Duplicate Shape / Duplicate Slide!
    {
        let b = Arc::clone(&bridge);
        on_key_with(
            "mod+d",
            KeyOptions {
                when: nsh_core::keymap::When::NotEditing,
                repeat: false,
                ..KeyOptions::default()
            },
            move |_| {
                if any_text_editor_active() || snapshot.with_untracked(|s| s.find_open) {
                    return;
                }
                let action = snapshot.with_untracked(|s| {
                    let doc = s.document.as_ref()?;
                    if !doc.access_mode.allows_in_place_save()
                        || s.effective_interaction_mode() != OfficeInteractionMode::Edit
                    {
                        return None;
                    }
                    match doc.engine {
                        OfficeEngineFamily::Xlsx => {
                            let sel_anchor = s.selection.as_ref().map(|sel| sel.anchor.as_str());
                            let (src_a1, dst_a1) =
                                crate::xlsx_grid::plan_xlsx_shortcut_fill(sel_anchor, false)?;
                            Some(OfficeEditOperation::XlsxFillRange {
                                sheet_index: s.active_sheet_index,
                                source_range_a1: src_a1,
                                target_range_a1: dst_a1,
                            })
                        }
                        OfficeEngineFamily::Pptx => {
                            if let Some(sel) = s.selection.as_ref()
                                && let Some(shape_id) = extract_shape_id(&sel.anchor)
                            {
                                Some(OfficeEditOperation::PptxDuplicateShape {
                                    slide_index: s.active_page_or_slide,
                                    shape_id,
                                })
                            } else {
                                Some(OfficeEditOperation::PptxDuplicateSlide {
                                    slide_index: s.active_page_or_slide,
                                })
                            }
                        }
                        _ => None,
                    }
                });
                if let Some(op) = action {
                    pending_xlsx_cut.set(None);
                    b.send(OfficeUiCommand::ApplyEdits(vec![op]));
                }
            },
        );
    }
    // `Mod+R`: Excel Fill Right (`XlsxFillRange`).
    {
        let b = Arc::clone(&bridge);
        on_key_with(
            "mod+r",
            KeyOptions {
                when: nsh_core::keymap::When::NotEditing,
                repeat: false,
                ..KeyOptions::default()
            },
            move |_| {
                if any_text_editor_active() || snapshot.with_untracked(|s| s.find_open) {
                    return;
                }
                let op = snapshot.with_untracked(|s| {
                    let doc = s.document.as_ref()?;
                    if doc.engine != OfficeEngineFamily::Xlsx
                        || !doc.access_mode.allows_in_place_save()
                        || s.effective_interaction_mode() != OfficeInteractionMode::Edit
                    {
                        return None;
                    }
                    let sel_anchor = s.selection.as_ref().map(|sel| sel.anchor.as_str());
                    let (src_a1, dst_a1) =
                        crate::xlsx_grid::plan_xlsx_shortcut_fill(sel_anchor, true)?;
                    Some(OfficeEditOperation::XlsxFillRange {
                        sheet_index: s.active_sheet_index,
                        source_range_a1: src_a1,
                        target_range_a1: dst_a1,
                    })
                });
                if let Some(op) = op {
                    pending_xlsx_cut.set(None);
                    b.send(OfficeUiCommand::ApplyEdits(vec![op]));
                }
            },
        );
    }
    // `Alt+=`: Excel AutoSum (`=SUM(...)`).
    {
        let b = Arc::clone(&bridge);
        on_key_with(
            "alt+=",
            KeyOptions {
                when: nsh_core::keymap::When::NotEditing,
                repeat: false,
                ..KeyOptions::default()
            },
            move |_| {
                if any_text_editor_active() || snapshot.with_untracked(|s| s.find_open) {
                    return;
                }
                let sum_op = snapshot.with_untracked(|s| {
                    let doc = s.document.as_ref()?;
                    if doc.engine != OfficeEngineFamily::Xlsx
                        || !doc.access_mode.allows_in_place_save()
                        || s.effective_interaction_mode() != OfficeInteractionMode::Edit
                    {
                        return None;
                    }
                    let sel_anchor = s.selection.as_ref().map(|sel| sel.anchor.as_str());
                    let vp = s.xlsx_viewport.as_ref();
                    let (dest_a1, formula) =
                        crate::xlsx_grid::plan_xlsx_autosum(sel_anchor, |r, c| {
                            vp.is_some_and(|v| {
                                v.cells.iter().any(|cell| {
                                    cell.row == r
                                        && cell.col == c
                                        && cell.value_kind
                                            == vibex_core::OfficeCellValueKind::Number
                                })
                            })
                        })?;
                    let sheet_name = vp
                        .map(|v| v.sheet_name.clone())
                        .unwrap_or_else(|| "Sheet1".to_owned());
                    Some((s.active_sheet_index, sheet_name, dest_a1, formula))
                });
                if let Some((sheet_index, sheet_name, dest_a1, formula)) = sum_op {
                    pending_xlsx_cut.set(None);
                    b.send(OfficeUiCommand::SelectAnchor {
                        anchor: format!("{sheet_name}!{dest_a1}"),
                        label: dest_a1.clone(),
                        formula_or_raw: Some(formula.clone()),
                        editable: true,
                    });
                    b.send(OfficeUiCommand::ApplyEdits(vec![
                        OfficeEditOperation::XlsxSetCellInput {
                            sheet_index,
                            cell_a1: dest_a1,
                            input: formula,
                        },
                    ]));
                }
            },
        );
    }
    {
        let b = Arc::clone(&bridge);
        on_key("alt+q", move |_| {
            if let Some(anchor) =
                snapshot.with_untracked(|s| s.selection.as_ref().map(|sel| sel.anchor.clone()))
            {
                b.send(OfficeUiCommand::QuoteSelectionToChat { anchor });
            }
        });
    }
    {
        let b = Arc::clone(&bridge);
        on_key("[", move |_| {
            if !any_text_editor_active() {
                b.send(OfficeUiCommand::ToggleNavigator);
            }
        });
    }
    {
        let b = Arc::clone(&bridge);
        on_key("]", move |_| {
            if !any_text_editor_active() {
                b.send(OfficeUiCommand::ToggleReviewDrawer);
            }
        });
    }
    let step_present_scale = move |delta_pct: i32, snap_to_fit: bool| {
        let (vw, vh) = viewport_size.get_untracked();
        let (compact, pw, ph) = snapshot.with_untracked(|s| {
            let cur = s.active_page_or_slide;
            let (pw, ph) = s
                .rendered_pages
                .iter()
                .find(|p| p.index == cur)
                .or_else(|| s.rendered_pages.first())
                .map(|p| (p.page_width_pt.max(100.0), p.page_height_pt.max(75.0)))
                .unwrap_or((720.0, 405.0));
            (s.compact_mode || vw < 720.0, pw, ph)
        });
        let cur_mode = present_scale_mode.get_untracked();
        let layout = compute_presentation_slide_layout(vw, vh, pw, ph, cur_mode, compact);
        present_scale_mode.set(step_presentation_scale(
            cur_mode,
            layout,
            delta_pct,
            snap_to_fit,
        ));
    };
    {
        let b = Arc::clone(&bridge);
        on_key("mod+=", move |_| {
            if stage_key.get_untracked() == StageMountKey::PptxPresentation {
                step_present_scale(PRESENTATION_ZOOM_STEP_PCT, true);
                return;
            }
            let cur = snapshot.with_untracked(|s| s.zoom_percent);
            b.send(OfficeUiCommand::SetZoomPercent((cur + 25).min(300)));
        });
    }
    {
        let b = Arc::clone(&bridge);
        on_key("mod+-", move |_| {
            if stage_key.get_untracked() == StageMountKey::PptxPresentation {
                step_present_scale(-PRESENTATION_ZOOM_STEP_PCT, true);
                return;
            }
            let cur = snapshot.with_untracked(|s| s.zoom_percent);
            b.send(OfficeUiCommand::SetZoomPercent(
                cur.saturating_sub(25).max(50),
            ));
        });
    }
    {
        let b = Arc::clone(&bridge);
        on_key("mod+0", move |_| {
            if stage_key.get_untracked() == StageMountKey::PptxPresentation {
                present_scale_mode.set(PresentationScaleMode::Fit);
                return;
            }
            b.send(OfficeUiCommand::FitZoomWidth);
        });
    }
    {
        on_key("f2", move |_| {
            let seed = snapshot.with_untracked(|s| {
                let editable_doc = s
                    .document
                    .as_ref()
                    .is_some_and(|d| d.access_mode.allows_in_place_save())
                    && s.effective_interaction_mode() == OfficeInteractionMode::Edit;
                let engine = s.document.as_ref().map(|d| d.engine);
                s.selection.as_ref().and_then(|sel| {
                    (editable_doc && sel.editable)
                        .then(|| (engine, sel.formula_or_raw.clone().unwrap_or_default()))
                })
            });
            if let Some((engine, text_val)) = seed {
                if engine == Some(OfficeEngineFamily::Xlsx) {
                    formula_draft.set(text_val);
                    formula_editing.set(true);
                } else {
                    ai_popover_open.set(false);
                    note_popover_open.set(false);
                    inline_edit_draft.set(text_val);
                    inline_edit_open.set(true);
                }
            }
        });
    }
    // Delete / Backspace clears active XLSX selection, deletes active PPTX shape,
    // or steps to the previous slide while in Presentation mode.
    for del_key in ["delete", "backspace"] {
        let b = Arc::clone(&bridge);
        on_key(del_key, move |_| {
            if any_text_editor_active() || snapshot.with_untracked(|s| s.find_open) {
                return;
            }
            snapshot.with_untracked(|s| {
                let Some(doc) = s.document.as_ref() else {
                    return;
                };
                if del_key == "backspace"
                    && doc.engine == OfficeEngineFamily::Pptx
                    && s.pptx_layout == OfficePptxViewLayout::Presentation
                {
                    if let OfficeFormatSummary::Pptx(p) = &doc.summary {
                        let hidden_flags: Vec<bool> = p.slides.iter().map(|sl| sl.hidden).collect();
                        let prev = next_visible_presentation_slide(
                            &hidden_flags,
                            s.active_page_or_slide,
                            -1,
                        );
                        if prev != s.active_page_or_slide {
                            b.send(OfficeUiCommand::SelectPageOrSlide(prev));
                        }
                    } else if s.active_page_or_slide > 0 {
                        b.send(OfficeUiCommand::SelectPageOrSlide(
                            s.active_page_or_slide - 1,
                        ));
                    }
                    return;
                }
                if !doc.access_mode.allows_in_place_save()
                    || s.effective_interaction_mode() != OfficeInteractionMode::Edit
                {
                    return;
                }
                match doc.engine {
                    OfficeEngineFamily::Xlsx => {
                        if s.selection.is_some() {
                            pending_xlsx_cut.set(None);
                            let range_a1 = active_xlsx_range_a1(s);
                            b.send(OfficeUiCommand::ApplyEdits(vec![
                                OfficeEditOperation::XlsxClearRange {
                                    sheet_index: s.active_sheet_index,
                                    range_a1,
                                },
                            ]));
                        }
                    }
                    OfficeEngineFamily::Pptx => {
                        if let Some(sel) = s.selection.as_ref()
                            && let Some(shape_id) = extract_shape_id(&sel.anchor)
                        {
                            b.send(OfficeUiCommand::ClearSelection);
                            b.send(OfficeUiCommand::ApplyEdits(vec![
                                OfficeEditOperation::PptxDeleteShape {
                                    slide_index: s.active_page_or_slide,
                                    shape_id,
                                },
                            ]));
                        }
                    }
                    _ => {}
                }
            });
        });
    }
    // PageUp / PageDown steps PPTX slides seamlessly.
    for (pg_key, delta) in [("pageup", -1i32), ("pagedown", 1i32)] {
        let b = Arc::clone(&bridge);
        on_key(pg_key, move |_| {
            if any_text_editor_active() {
                return;
            }
            snapshot.with_untracked(|s| {
                if let Some(doc) = s.document.as_ref()
                    && let OfficeFormatSummary::Pptx(p) = &doc.summary
                    && p.slide_count > 0
                {
                    let next = if s.pptx_layout == OfficePptxViewLayout::Presentation {
                        let hidden_flags: Vec<bool> = p.slides.iter().map(|sl| sl.hidden).collect();
                        next_visible_presentation_slide(
                            &hidden_flags,
                            s.active_page_or_slide,
                            delta,
                        )
                    } else {
                        let cur = s.active_page_or_slide as i32;
                        (cur + delta).clamp(0, (p.slide_count - 1) as i32) as usize
                    };
                    if next != s.active_page_or_slide {
                        b.send(OfficeUiCommand::SelectPageOrSlide(next));
                    }
                }
            });
        });
    }
    // Arrow nudging (`1 pt` / `Shift+Arrow` `10 pt`) on selected PPTX shape, or slide navigation in Presentation.
    for (arrow_key, dx, dy) in [
        ("up", 0i32, -1i32),
        ("down", 0, 1),
        ("left", -1, 0),
        ("right", 1, 0),
        ("shift+up", 0, -10),
        ("shift+down", 0, 10),
        ("shift+left", -10, 0),
        ("shift+right", 10, 0),
    ] {
        let b = Arc::clone(&bridge);
        on_key(arrow_key, move |_| {
            if any_text_editor_active() || snapshot.with_untracked(|s| s.find_open) {
                return;
            }
            snapshot.with_untracked(|s| {
                let Some(doc) = s.document.as_ref() else {
                    return;
                };
                if doc.engine != OfficeEngineFamily::Pptx {
                    return;
                }
                if s.pptx_layout == OfficePptxViewLayout::Presentation
                    || (s.pptx_layout == OfficePptxViewLayout::SingleSlide
                        && (s.effective_interaction_mode() != OfficeInteractionMode::Edit
                            || s.selection.is_none()))
                {
                    if let OfficeFormatSummary::Pptx(p) = &doc.summary
                        && p.slide_count > 0
                    {
                        let step = if dx < 0 || dy < 0 { -1i32 } else { 1i32 };
                        let next = if s.pptx_layout == OfficePptxViewLayout::Presentation {
                            let hidden_flags: Vec<bool> =
                                p.slides.iter().map(|sl| sl.hidden).collect();
                            next_visible_presentation_slide(
                                &hidden_flags,
                                s.active_page_or_slide,
                                step,
                            )
                        } else {
                            ((s.active_page_or_slide as i32) + step)
                                .clamp(0, (p.slide_count - 1) as i32)
                                as usize
                        };
                        if next != s.active_page_or_slide {
                            b.send(OfficeUiCommand::SelectPageOrSlide(next));
                        }
                    }
                    return;
                }
                if s.pptx_layout == OfficePptxViewLayout::SingleSlide
                    && s.effective_interaction_mode() == OfficeInteractionMode::Edit
                    && doc.access_mode.allows_in_place_save()
                    && let Some(sel) = s.selection.as_ref()
                    && let Some(shape_id) = extract_shape_id(&sel.anchor)
                    && let Some(slide_entry) = s
                        .rendered_pages
                        .iter()
                        .find(|p| p.index == s.active_page_or_slide)
                    && let Some(hit) = slide_entry
                        .interactive_boxes
                        .iter()
                        .find(|h| h.anchor == sel.anchor)
                {
                    let px_to_pt_x = if slide_entry.width_px > 0 {
                        slide_entry.page_width_pt / (slide_entry.width_px as f32)
                    } else {
                        0.75
                    };
                    let px_to_pt_y = if slide_entry.height_px > 0 {
                        slide_entry.page_height_pt / (slide_entry.height_px as f32)
                    } else {
                        0.75
                    };
                    let cur_x = (hit.x_px * px_to_pt_x).round() as i32;
                    let cur_y = (hit.y_px * px_to_pt_y).round() as i32;
                    let cur_w = (hit.width_px * px_to_pt_x).round().max(24.0) as i32;
                    let cur_h = (hit.height_px * px_to_pt_y).round().max(18.0) as i32;
                    let max_x = (slide_entry.page_width_pt.round() as i32 - cur_w).max(0);
                    let max_y = (slide_entry.page_height_pt.round() as i32 - cur_h).max(0);

                    b.send(OfficeUiCommand::ApplyEdits(vec![
                        OfficeEditOperation::PptxTransformShape {
                            slide_index: s.active_page_or_slide,
                            shape_id,
                            x_pt: (cur_x + dx).clamp(0, max_x),
                            y_pt: (cur_y + dy).clamp(0, max_y),
                            width_pt: cur_w,
                            height_pt: cur_h,
                        },
                    ]));
                }
            });
        });
    }
    {
        let b = Arc::clone(&bridge);
        on_key("tab", move |_| {
            if any_text_editor_active() {
                return;
            }
            let in_form = snapshot.with_untracked(|s| {
                s.form_fill_highlight
                    || s.selection
                        .as_ref()
                        .is_some_and(|sel| sel.anchor.starts_with("sdt:"))
            });
            if in_form {
                b.send(OfficeUiCommand::StepFormField { forward: true });
            }
        });
    }
    {
        let b = Arc::clone(&bridge);
        on_key("shift+tab", move |_| {
            if any_text_editor_active() {
                return;
            }
            let in_form = snapshot.with_untracked(|s| {
                s.form_fill_highlight
                    || s.selection
                        .as_ref()
                        .is_some_and(|sel| sel.anchor.starts_with("sdt:"))
            });
            if in_form {
                b.send(OfficeUiCommand::StepFormField { forward: false });
            }
        });
    }
    {
        let b = Arc::clone(&bridge);
        on_key("escape", move |_| {
            if place_open.get_untracked() {
                place_open.set(false);
            } else if more_open.get_untracked() {
                more_open.set(false);
            } else if font_popover_open.get_untracked() {
                font_popover_open.set(false);
            } else if dock_popover.get_untracked() != OfficeDockPopover::None {
                dock_popover.set(OfficeDockPopover::None);
            } else if ai_popover_open.get_untracked() {
                ai_popover_open.set(false);
            } else if note_popover_open.get_untracked() {
                note_popover_open.set(false);
            } else if sheet_renaming.get_untracked().is_some() {
                sheet_renaming.set(None);
            } else if inline_edit_open.get_untracked() {
                inline_edit_open.set(false);
            } else if formula_editing.get_untracked() {
                formula_editing.set(false);
            } else if name_box_editing.get_untracked() {
                name_box_editing.set(false);
            } else if notes_editing.get_untracked() {
                notes_editing.set(false);
            } else if snapshot
                .with_untracked(|s| s.pptx_layout == OfficePptxViewLayout::Presentation)
            {
                b.send(OfficeUiCommand::SetPptxLayout(
                    OfficePptxViewLayout::SingleSlide,
                ));
            } else if snapshot.with_untracked(|s| s.find_open) {
                replace_open.set(false);
                b.send(OfficeUiCommand::SetFindOpen(false));
            } else if format_painter_source.get_untracked().is_some() {
                format_painter_source.set(None);
            } else if pending_xlsx_cut.get_untracked().is_some() {
                pending_xlsx_cut.set(None);
            } else if !pptx_multi_select.get_untracked().is_empty() {
                pptx_multi_select.set(Vec::new());
            } else if snapshot.with_untracked(|s| s.selection.is_some()) {
                b.send(OfficeUiCommand::ClearSelection);
            } else if snapshot.with_untracked(|s| s.review_drawer_open) {
                b.send(OfficeUiCommand::ToggleReviewDrawer);
            }
        });
    }

    let b_top = Arc::clone(&bridge);
    let b_pinch = Arc::clone(&bridge);
    let b_stage = Arc::clone(&bridge);
    let b_islands = Arc::clone(&bridge);
    let b_menus = bridge;
    let place_anchor_top = place_anchor;
    let more_anchor_top = more_anchor;
    let font_anchor_islands = font_anchor;

    view()
        .w_full()
        .h_full()
        .flex_col()
        .bg(move || {
            OfficeTheme::from_snapshot(&effective_snap.get())
                .base
                .canvas_bg
        })
        .on_layout(move |bounds: &Bounds<Points>| {
            let w = bounds.size.width.0;
            let h = bounds.size.height.0;
            if w > 0.0 && h > 0.0 {
                let (prev_w, prev_h) = viewport_size.get_untracked();
                if (w - prev_w).abs() > 1.0 || (h - prev_h).abs() > 1.0 {
                    viewport_size.set((w, h));
                }
            }
        })
        // 1. Reactive Top Bar & Advisory Banners (isolated from stage Scroll/DataTable!)
        .child(dynamic(move || {
            let snap = effective_snap.get();
            let theme = OfficeTheme::from_snapshot(&snap);
            let in_presentation = snap.mode == OfficeSurfaceMode::Workbench
                && snap
                    .document
                    .as_ref()
                    .is_some_and(|d| d.engine == OfficeEngineFamily::Pptx)
                && snap.pptx_layout == OfficePptxViewLayout::Presentation;

            if in_presentation {
                return view().into_element();
            }

            let mut top_stack = view().w_full().flex_shrink_0().flex_col();
            top_stack = top_stack.child(render_toolbar(
                &snap,
                theme,
                &place_anchor_top,
                place_open,
                &more_anchor_top,
                more_open,
                Arc::clone(&b_top),
            ));
            if snap.external_disk_conflict {
                top_stack = top_stack.child(render_external_conflict_banner(
                    &snap,
                    theme,
                    Arc::clone(&b_top),
                ));
            }
            if let Some(refusal) = snap.edit_refusal.as_ref() {
                top_stack = top_stack.child(render_edit_refusal_banner(
                    &snap,
                    refusal,
                    theme,
                    Arc::clone(&b_top),
                ));
            }
            if snap.find_open {
                top_stack = top_stack.child(render_find_bar(
                    &snap,
                    replace_open,
                    replace_draft,
                    theme,
                    Arc::clone(&b_top),
                ));
            }
            top_stack.into_element()
        }))
        // 2. Persistent Stage + Sibling Floating Islands Overlay
        .child(
            view()
                .flex_1()
                .w_full()
                .min_h(px(0.0))
                .relative()
                .overflow_hidden()
                .bg(move || OfficeTheme::from_snapshot(&effective_snap.get()).stage_well_bg)
                .on_pinch(move |e: &PinchEvent| {
                    if e.phase == PinchPhase::Start {
                        pinch_zoom_accum.set(0.0);
                    }
                    if stage_key.get_untracked() == StageMountKey::PptxPresentation {
                        let (vw, vh) = viewport_size.get_untracked();
                        let (compact, pw, ph) = snapshot.with_untracked(|s| {
                            let cur = s.active_page_or_slide;
                            let (pw, ph) = s
                                .rendered_pages
                                .iter()
                                .find(|p| p.index == cur)
                                .or_else(|| s.rendered_pages.first())
                                .map(|p| (p.page_width_pt.max(100.0), p.page_height_pt.max(75.0)))
                                .unwrap_or((720.0, 405.0));
                            (s.compact_mode || vw < 720.0, pw, ph)
                        });
                        let cur_mode = present_scale_mode.get_untracked();
                        let layout =
                            compute_presentation_slide_layout(vw, vh, pw, ph, cur_mode, compact);
                        let next_acc = pinch_zoom_accum.get_untracked()
                            + (layout.effective_percent as f32) * e.delta.0;
                        let step = next_acc.trunc() as i32;
                        if step != 0 {
                            pinch_zoom_accum.set(next_acc - step as f32);
                            present_scale_mode
                                .set(step_presentation_scale(cur_mode, layout, step, false));
                        } else {
                            pinch_zoom_accum.set(next_acc);
                        }
                        return;
                    }
                    let cur = snapshot.with_untracked(|s| s.zoom_percent);
                    let next_acc = pinch_zoom_accum.get_untracked() + (cur as f32) * e.delta.0;
                    let step = next_acc.trunc() as i32;
                    if step != 0 {
                        pinch_zoom_accum.set(next_acc - step as f32);
                        let next_zoom = (cur as i32 + step).clamp(50, 300) as u16;
                        if next_zoom != cur {
                            b_pinch.send(OfficeUiCommand::SetZoomPercent(next_zoom));
                        }
                    } else {
                        pinch_zoom_accum.set(next_acc);
                    }
                })
                // 2a. Persistent Stage Host: ONLY remounts when `stage_key` discriminant changes!
                .child(dynamic(move || {
                    let key = stage_key.get();
                    render_persistent_stage_by_key(
                        key,
                        effective_snap,
                        viewport_size,
                        inline_edit_open,
                        inline_edit_draft,
                        name_box_editing,
                        name_box_draft,
                        formula_editing,
                        formula_draft,
                        pending_xlsx_cut,
                        format_painter_source,
                        dock_popover,
                        docx_tool_state.table_style_target,
                        data_tool_state.comment_draft,
                        notes_editing,
                        notes_draft,
                        pptx_multi_select,
                        present_scale_mode,
                        present_elapsed_secs,
                        present_notes_open,
                        ai_popover_open,
                        note_popover_open,
                        Arc::clone(&b_stage),
                    )
                }))
                // 2b. Floating Islands & Concentric Bottom Dock (sibling overlay — never remounts stage!)
                .child(dynamic(move || {
                    let snap = effective_snap.get();
                    if snap.mode == OfficeSurfaceMode::GitDiff
                        || !matches!(snap.phase, OfficeContentPhase::Ready)
                    {
                        return view().into_element();
                    }
                    let Some(doc) = snap.document.as_ref() else {
                        return view().into_element();
                    };
                    let is_unsupported =
                        matches!(
                            doc.engine,
                            OfficeEngineFamily::VsdxReserved
                                | OfficeEngineFamily::LegacyUnsupported
                        ) || matches!(doc.summary, OfficeFormatSummary::Unsupported(_));
                    let in_presentation = doc.engine == OfficeEngineFamily::Pptx
                        && snap.pptx_layout == OfficePptxViewLayout::Presentation;
                    if is_unsupported || in_presentation {
                        return view().into_element();
                    }

                    let theme = OfficeTheme::from_snapshot(&snap);
                    let mut overlay = view()
                        .absolute()
                        .inset_0()
                        .pointer_events(PointerEvents::BoxNone);

                    if snap.navigator_open
                        && !snap.compact_mode
                        && doc.engine != OfficeEngineFamily::Metafile
                    {
                        overlay = overlay.child(render_navigator(
                            &snap,
                            doc,
                            theme,
                            Arc::clone(&b_islands),
                        ));
                    }

                    if snap.review_drawer_open && !snap.compact_mode {
                        overlay = overlay.child(render_review_drawer(
                            &snap,
                            doc,
                            note_draft,
                            theme,
                            Arc::clone(&b_islands),
                        ));
                    }

                    let active_dock_pop = dock_popover.get();
                    if active_dock_pop != OfficeDockPopover::None {
                        overlay = overlay.child(render_dock_popover_overlay(
                            &snap,
                            active_dock_pop,
                            dock_popover,
                            conditional_threshold_draft,
                            filter_popover_state,
                            hyperlink_popover_state,
                            data_tool_state,
                            docx_tool_state,
                            pptx_tool_state,
                            theme,
                            Arc::clone(&b_islands),
                        ));
                    }
                    if ai_popover_open.get() {
                        overlay = overlay.child(render_floating_ai_popover(
                            &snap,
                            doc,
                            ai_popover_open,
                            ai_prompt_draft,
                            theme,
                            Arc::clone(&b_islands),
                        ));
                    }
                    if note_popover_open.get() {
                        overlay = overlay.child(render_floating_note_popover(
                            &snap,
                            doc,
                            note_popover_open,
                            note_draft,
                            theme,
                            Arc::clone(&b_islands),
                        ));
                    }

                    overlay = overlay.child(render_bottom_floating_dock(
                        &snap,
                        doc,
                        theme,
                        dock_popover,
                        filter_popover_state,
                        docx_tool_state,
                        format_painter_source,
                        ai_popover_open,
                        note_popover_open,
                        sheet_renaming,
                        sheet_rename_draft,
                        &font_anchor_islands,
                        font_popover_open,
                        Arc::clone(&b_islands),
                    ));

                    overlay.into_element()
                })),
        )
        // 3. Anchored Top-Level Popovers & Compact Mobile Review Bottom-Sheet
        .child(dynamic(move || {
            let snap = effective_snap.get();
            let Some(doc) = snap.document.as_ref() else {
                return view().into_element();
            };
            let theme = OfficeTheme::from_snapshot(&snap);
            let base = theme.base;
            let mut popovers = view();

            if place_open.get() {
                popovers = popovers.child(render_place_jump_popover(
                    &snap,
                    doc,
                    &place_anchor,
                    place_open,
                    theme,
                    Arc::clone(&b_menus),
                ));
            }
            if more_open.get() {
                popovers = popovers.child(render_more_menu_overlay(
                    &snap,
                    doc,
                    &more_anchor,
                    more_open,
                    theme,
                    Arc::clone(&b_menus),
                ));
            }
            if font_popover_open.get() {
                popovers = popovers.child(render_font_substitution_popover(
                    &snap,
                    doc,
                    &font_anchor,
                    font_popover_open,
                    theme,
                ));
            }
            if snap.compact_mode && snap.review_drawer_open {
                let b_close = Arc::clone(&b_menus);
                popovers = popovers.child(bottom_sheet_drawer(
                    snap.locale.tr("Review stream", "审阅流", "審閱流"),
                    None,
                    520.0,
                    render_review_drawer(&snap, doc, note_draft, theme, Arc::clone(&b_menus)),
                    None,
                    base,
                    move || b_close.send(OfficeUiCommand::ToggleReviewDrawer),
                ));
            }
            popovers.into_element()
        }))
}

#[allow(clippy::too_many_arguments)]
fn render_persistent_stage_by_key(
    key: StageMountKey,
    effective_snap: Memo<Arc<OfficeUiSnapshot>>,
    viewport_size: Signal<(f32, f32)>,
    inline_edit_open: Signal<bool>,
    inline_edit_draft: Signal<String>,
    name_box_editing: Signal<bool>,
    name_box_draft: Signal<String>,
    formula_editing: Signal<bool>,
    formula_draft: Signal<String>,
    pending_xlsx_cut: Signal<Option<PendingXlsxCut>>,
    format_painter_source: Signal<Option<(usize, String)>>,
    dock_popover: Signal<OfficeDockPopover>,
    table_style_target: Signal<Option<(String, usize, usize)>>,
    comment_draft: Signal<String>,
    notes_editing: Signal<bool>,
    notes_draft: Signal<String>,
    pptx_multi_select: Signal<Vec<String>>,
    present_scale_mode: Signal<PresentationScaleMode>,
    present_elapsed_secs: Signal<u64>,
    present_notes_open: Signal<bool>,
    ai_popover_open: Signal<bool>,
    note_popover_open: Signal<bool>,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    match key {
        StageMountKey::DocxFlow => render_persistent_docx_flow_stage(
            effective_snap,
            inline_edit_open,
            inline_edit_draft,
            dock_popover,
            table_style_target,
            ai_popover_open,
            note_popover_open,
            bridge,
        ),
        StageMountKey::DocxPrintPages => render_persistent_docx_pages_stage(
            effective_snap,
            inline_edit_open,
            inline_edit_draft,
            ai_popover_open,
            note_popover_open,
            bridge,
        ),
        StageMountKey::Xlsx => render_persistent_xlsx_stage(
            effective_snap,
            name_box_editing,
            name_box_draft,
            formula_editing,
            formula_draft,
            pending_xlsx_cut,
            format_painter_source,
            dock_popover,
            comment_draft,
            ai_popover_open,
            note_popover_open,
            bridge,
        ),
        StageMountKey::PptxSingleSlide => render_persistent_pptx_single_stage(
            effective_snap,
            inline_edit_open,
            inline_edit_draft,
            notes_editing,
            notes_draft,
            pptx_multi_select,
            ai_popover_open,
            note_popover_open,
            bridge,
        ),
        StageMountKey::PptxSlideWall => render_persistent_pptx_wall_stage(effective_snap, bridge),
        StageMountKey::Metafile => render_persistent_metafile_stage(effective_snap, bridge),
        StageMountKey::GitDiff => view()
            .w_full()
            .h_full()
            .child(dynamic(move || {
                let snap = effective_snap.get();
                let theme = OfficeTheme::from_snapshot(&snap);
                render_git_diff_stage(&snap, theme, Arc::clone(&bridge))
            }))
            .into_element(),
        StageMountKey::PptxPresentation => render_persistent_pptx_presentation_stage(
            effective_snap,
            viewport_size,
            present_scale_mode,
            present_elapsed_secs,
            present_notes_open,
            bridge,
        ),
        StageMountKey::Empty => view()
            .w_full()
            .h_full()
            .child(dynamic(move || {
                let snap = effective_snap.get();
                let locale = snap.locale;
                let base = OfficeTheme::from_snapshot(&snap).base;
                let b_docx = Arc::clone(&bridge);
                let b_xlsx = Arc::clone(&bridge);
                let b_pptx = Arc::clone(&bridge);
                let create_actions = view()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(secondary_btn(
                        locale.tr("New .docx", "新建 .docx", "新增 .docx"),
                        Some(icons::plus()),
                        false,
                        false,
                        28.0,
                        base,
                        move || {
                            b_docx
                                .send(OfficeUiCommand::CreateBlankDocument(OfficeCreateKind::Docx))
                        },
                    ))
                    .child(secondary_btn(
                        locale.tr("New .xlsx", "新建 .xlsx", "新增 .xlsx"),
                        Some(icons::plus()),
                        false,
                        false,
                        28.0,
                        base,
                        move || {
                            b_xlsx
                                .send(OfficeUiCommand::CreateBlankDocument(OfficeCreateKind::Xlsx))
                        },
                    ))
                    .child(secondary_btn(
                        locale.tr("New .pptx", "新建 .pptx", "新增 .pptx"),
                        Some(icons::plus()),
                        false,
                        false,
                        28.0,
                        base,
                        move || {
                            b_pptx
                                .send(OfficeUiCommand::CreateBlankDocument(OfficeCreateKind::Pptx))
                        },
                    ))
                    .into_element();

                view()
                    .w_full()
                    .h_full()
                    .p(px(24.0))
                    .child(empty_state(
                        icons::file_text(),
                        locale.tr("No Office document open", "未打开办公文档", "未開啟辦公文件"),
                        Some(
                            locale
                                .tr(
                                    "Select a .docx, .xlsx, .pptx, template, or .emf/.wmf file, or create a blank document.",
                                    "从工作区选择办公文件或直接创建空白文档、工作簿与演示文稿。",
                                    "從工作區選取辦公檔案或直接建立空白文件、活頁簿與簡報。",
                                )
                                .to_owned(),
                        ),
                        Some(create_actions),
                        base,
                    ))
                    .into_element()
            }))
            .into_element(),
        StageMountKey::Loading => view()
            .w_full()
            .h_full()
            .child(dynamic(move || {
                let snap = effective_snap.get();
                let base = OfficeTheme::from_snapshot(&snap).base;
                view()
                    .w_full()
                    .h_full()
                    .p(px(24.0))
                    .child(empty_state(
                        icons::file_text(),
                        snap.locale.tr(
                            "Opening Office document",
                            "正在打开办公文档",
                            "正在開啟辦公文件",
                        ),
                        None,
                        None,
                        base,
                    ))
                    .into_element()
            }))
            .into_element(),
        StageMountKey::Closed => view()
            .w_full()
            .h_full()
            .child(dynamic(move || {
                let snap = effective_snap.get();
                let base = OfficeTheme::from_snapshot(&snap).base;
                view()
                    .w_full()
                    .h_full()
                    .p(px(24.0))
                    .child(empty_state(
                        icons::archive(),
                        snap.locale.tr(
                            "Office document closed",
                            "办公文档已关闭并释放内存",
                            "辦公文件已關閉並釋放記憶體",
                        ),
                        None,
                        None,
                        base,
                    ))
                    .into_element()
            }))
            .into_element(),
        StageMountKey::Error => view()
            .w_full()
            .h_full()
            .child(dynamic(move || {
                let snap = effective_snap.get();
                let locale = snap.locale;
                let base = OfficeTheme::from_snapshot(&snap).base;
                let (code, message) = match &snap.phase {
                    OfficeContentPhase::Error { code, message } => (code.clone(), message.clone()),
                    _ => (String::new(), String::new()),
                };
                let b_retry = Arc::clone(&bridge);
                let b_sys = Arc::clone(&bridge);
                let mut actions = view()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(primary_btn(
                        locale.tr("Retry", "重试", "重試"),
                        Some(icons::refresh()),
                        false,
                        28.0,
                        base,
                        move || b_retry.send(OfficeUiCommand::RetryLoad),
                    ));
                if snap.system_open_available {
                    actions = actions.child(secondary_btn(
                        locale.tr("Open in system app", "系统打开", "系統開啟"),
                        Some(icons::external_link()),
                        false,
                        false,
                        28.0,
                        base,
                        move || b_sys.send(OfficeUiCommand::OpenInSystemApp),
                    ));
                }
                view()
                    .w_full()
                    .h_full()
                    .p(px(24.0))
                    .child(empty_state(
                        icons::alert_triangle(),
                        locale.tr(
                            "Could not open Office document",
                            "无法打开办公文档",
                            "無法開啟辦公文件",
                        ),
                        Some(format!("{message} ({code})")),
                        Some(actions.into_element()),
                        base,
                    ))
                    .into_element()
            }))
            .into_element(),
        StageMountKey::Unsupported => view()
            .w_full()
            .h_full()
            .child(dynamic(move || {
                let snap = effective_snap.get();
                let Some(doc) = snap.document.as_ref() else {
                    return view().w_full().h_full().into_element();
                };
                let theme = OfficeTheme::from_snapshot(&snap);
                render_unsupported_stage(&snap, doc, theme, Arc::clone(&bridge))
            }))
            .into_element(),
    }
}

fn render_unsupported_stage(
    snap: &OfficeUiSnapshot,
    doc: &OfficeDocumentSnapshot,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;
    let detail = match &doc.summary {
        OfficeFormatSummary::Unsupported(u) if u.reason_code.contains("legacy") => locale.tr(
            "Legacy binary .doc / .xls / .ppt files are not edited in-app. Open in your system office suite or convert to OOXML (.docx / .xlsx / .pptx).",
            "传统二进制 .doc / .xls / .ppt 格式不在内置引擎中解析，可使用系统办公应用打开或另存为 .docx / .xlsx / .pptx。",
            "傳統二進位 .doc / .xls / .ppt 格式不在內建引擎中解析，可使用系統辦公應用開啟或另存為 .docx / .xlsx / .pptx。",
        ),
        _ => locale.tr(
            "Visio (.vsdx) preview is reserved; open in a compatible desktop viewer.",
            "Visio (.vsdx) 预览已预留扩展槽位，当前可使用系统应用打开查看。",
            "Visio (.vsdx) 預覽已預留擴充槽位，目前可使用系統應用開啟檢視。",
        ),
    };
    let action = snap.system_open_available.then(|| {
        primary_btn(
            locale.tr("Open in system app", "系统打开", "系統開啟"),
            Some(icons::external_link()),
            false,
            28.0,
            base,
            move || bridge.send(OfficeUiCommand::OpenInSystemApp),
        )
    });
    view()
        .w_full()
        .h_full()
        .p(px(24.0))
        .bg(base.canvas_bg)
        .child(empty_state(
            icons::file_text(),
            format!(".{}", doc.detected_extension),
            Some(detail.to_owned()),
            action,
            base,
        ))
        .into_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xlsx_grid::col_index_to_letters;
    use vibex_core::{
        OfficeAccessMode, OfficeCellValueKind, OfficeDocxSummary, OfficeProposalChangeHunk,
        OfficeProposalId, OfficeProposalStatus, OfficeProposalSummary, OfficeSessionId,
        OfficeSheetViewport, OfficeVariantRole, OfficeViewportCell,
    };

    #[test]
    fn ptr_eq_arc_compares_by_pointer_identity_in_o1() {
        let a = PtrEqArc::new(vec![1u8; 4096]);
        let a_clone = a.clone();
        let b = PtrEqArc::new(vec![1u8; 4096]);
        assert_eq!(a, a_clone);
        assert_ne!(a, b);
    }

    #[test]
    fn xlsx_column_index_converts_accurately_across_single_and_multi_letter_columns() {
        assert_eq!(col_index_to_letters(0), "A");
        assert_eq!(col_index_to_letters(25), "Z");
        assert_eq!(col_index_to_letters(26), "AA");
        assert_eq!(col_index_to_letters(27), "AB");
        assert_eq!(col_index_to_letters(51), "AZ");
        assert_eq!(col_index_to_letters(52), "BA");
        assert_eq!(col_index_to_letters(701), "ZZ");
        assert_eq!(col_index_to_letters(702), "AAA");
    }

    #[test]
    fn client_side_viewport_selection_stats_and_table_selection_map_accurately() {
        let vp = OfficeSheetViewport {
            doc_version: "v1".to_owned(),
            sheet_index: 0,
            sheet_name: "Orders".to_owned(),
            total_rows: 100,
            total_cols: 12,
            frozen_rows: 1,
            frozen_cols: 0,
            row_start: 0,
            col_start: 0,
            row_count: 40,
            col_count: 16,
            column_widths_pt: vec![100.0; 16],
            row_heights_pt: vec![24.0; 40],
            cells: vec![
                OfficeViewportCell {
                    row: 1,
                    col: 2,
                    a1: "C2".to_owned(),
                    display_value: "120.5".to_owned(),
                    raw_input: "120.5".to_owned(),
                    formula: None,
                    value_kind: OfficeCellValueKind::Number,
                    bold: false,
                    italic: false,
                    text_color: None,
                    fill_color: None,
                    horizontal_align: None,
                    merge_span: None,
                    wrap_text: false,
                    has_border: false,
                    underline: false,
                    strikethrough: false,
                    font_size_pt: None,
                    vertical_align: None,
                    hyperlink: None,
                    comment: None,
                    comment_author: None,
                    validation_options: None,
                },
                OfficeViewportCell {
                    row: 2,
                    col: 2,
                    a1: "C3".to_owned(),
                    display_value: "79.5".to_owned(),
                    raw_input: "79.5".to_owned(),
                    formula: None,
                    value_kind: OfficeCellValueKind::Number,
                    bold: false,
                    italic: false,
                    text_color: None,
                    fill_color: None,
                    horizontal_align: None,
                    merge_span: None,
                    wrap_text: false,
                    has_border: false,
                    underline: false,
                    strikethrough: false,
                    font_size_pt: None,
                    vertical_align: None,
                    hyperlink: None,
                    comment: None,
                    comment_author: None,
                    validation_options: None,
                },
                OfficeViewportCell {
                    row: 3,
                    col: 2,
                    a1: "C4".to_owned(),
                    display_value: "Paid".to_owned(),
                    raw_input: "Paid".to_owned(),
                    formula: None,
                    value_kind: OfficeCellValueKind::Text,
                    bold: false,
                    italic: false,
                    text_color: None,
                    fill_color: None,
                    horizontal_align: None,
                    merge_span: None,
                    wrap_text: false,
                    has_border: false,
                    underline: false,
                    strikethrough: false,
                    font_size_pt: None,
                    vertical_align: None,
                    hyperlink: None,
                    comment: None,
                    comment_author: None,
                    validation_options: None,
                },
            ],
            selection_stats: None,
            charts: Vec::new(),
            hidden_rows: Vec::new(),
            hidden_cols: Vec::new(),
            auto_filter_range: None,
            active_column_filter: None,
        };

        let stats =
            compute_viewport_selection_stats(&vp, "Orders!C2:C4").expect("in-viewport stats");
        assert_eq!(stats.non_empty_count, 3);
        assert_eq!(stats.numeric_count, 2);
        assert_eq!(stats.sum, Some(200.0));
        assert_eq!(stats.average, Some(100.0));
        assert!(
            compute_viewport_selection_stats(&vp, "Orders!C2:C90").is_none(),
            "range extending past cached viewport returns None for backend fallback"
        );

        let mapped = map_anchor_to_table_selection("Orders!C2:D4", 1, 16).expect("mapped sel");
        assert_eq!(mapped.row, Some(1));
        assert_eq!(mapped.column, Some(1));
        assert!(mapped.range.is_some());
    }

    #[test]
    fn stage_mount_key_stays_identical_across_selection_mode_and_edit_revisions() {
        let doc = OfficeDocumentSnapshot {
            session_id: OfficeSessionId::new(),
            workspace_id: None,
            path: Some("notes.docx".to_owned()),
            detected_extension: "docx".to_owned(),
            engine: OfficeEngineFamily::Docx,
            role: OfficeVariantRole::Document,
            access_mode: OfficeAccessMode::Editable,
            doc_version: "v1".to_owned(),
            fs_revision: None,
            dirty: false,
            can_undo: false,
            can_redo: false,
            can_export_pdf: true,
            summary: OfficeFormatSummary::Docx(OfficeDocxSummary {
                body_paragraphs: 5,
                body_tables: 1,
                sections: 1,
                headers: 0,
                footers: 0,
                footnotes: 0,
                endnotes: 0,
                content_controls: 0,
                page_orientation: Some("portrait".to_owned()),
                page_size_name: Some("A4".to_owned()),
                margin_preset: Some("normal".to_owned()),
                header_text: None,
                footer_text: None,
                has_page_numbers: false,
            }),
            proposals: Vec::new(),
            font_substitutions: Vec::new(),
        };
        let mut s1 = OfficeUiSnapshot {
            phase: OfficeContentPhase::Ready,
            document: Some(PtrEqArc::new(doc)),
            ..OfficeUiSnapshot::default()
        };
        let k1 = StageMountKey::from_snapshot(&s1);
        s1.revision = 42;
        s1.interaction_mode = OfficeInteractionMode::Review;
        s1.review_drawer_open = true;
        s1.selection = Some(OfficeActiveSelection {
            anchor: "p2".to_owned(),
            label: "Intro".to_owned(),
            formula_or_raw: Some("Hello".to_owned()),
            editable: true,
        });
        let k2 = StageMountKey::from_snapshot(&s1);
        assert_eq!(k1, k2);
    }

    #[test]
    fn snapshot_tracks_pending_proposals_review_notes_and_human_scope() {
        let doc = OfficeDocumentSnapshot {
            session_id: OfficeSessionId::new(),
            workspace_id: None,
            path: Some("specs/contract.docx".to_owned()),
            detected_extension: "docx".to_owned(),
            engine: OfficeEngineFamily::Docx,
            role: OfficeVariantRole::Document,
            access_mode: OfficeAccessMode::Editable,
            doc_version: "abc-1".to_owned(),
            fs_revision: None,
            dirty: false,
            can_undo: false,
            can_redo: false,
            can_export_pdf: true,
            summary: OfficeFormatSummary::Docx(OfficeDocxSummary {
                body_paragraphs: 12,
                body_tables: 1,
                sections: 1,
                headers: 0,
                footers: 0,
                footnotes: 0,
                endnotes: 0,
                content_controls: 2,
                page_orientation: Some("portrait".to_owned()),
                page_size_name: Some("A4".to_owned()),
                margin_preset: Some("normal".to_owned()),
                header_text: None,
                footer_text: None,
                has_page_numbers: false,
            }),
            proposals: vec![
                OfficeProposalSummary {
                    proposal_id: OfficeProposalId::new(),
                    author: "Analyst (Bot)".to_owned(),
                    note: Some("Tighten liability cap".to_owned()),
                    status: OfficeProposalStatus::Pending,
                    base_version: "abc-1".to_owned(),
                    hunks: vec![OfficeProposalChangeHunk {
                        anchor: "p4".to_owned(),
                        before_excerpt: "Unlimited".to_owned(),
                        after_excerpt: "12 months fees".to_owned(),
                    }],
                    recalculated_cells: 0,
                    verify_report: None,
                },
                OfficeProposalSummary {
                    proposal_id: OfficeProposalId::new(),
                    author: "Analyst (Bot)".to_owned(),
                    note: None,
                    status: OfficeProposalStatus::Accepted,
                    base_version: "abc-0".to_owned(),
                    hunks: vec![OfficeProposalChangeHunk {
                        anchor: "p1".to_owned(),
                        before_excerpt: "Draft".to_owned(),
                        after_excerpt: "Final".to_owned(),
                    }],
                    recalculated_cells: 0,
                    verify_report: None,
                },
            ],
            font_substitutions: Vec::new(),
        };

        let notes = vec![OfficeReviewNote {
            id: 1,
            anchor: "p8".to_owned(),
            target_label: "导师预备清单".to_owned(),
            text: "补充案例时长标注".to_owned(),
            page_or_slide: Some(0),
            sheet_index: None,
        }];

        let snap = OfficeUiSnapshot {
            document: Some(PtrEqArc::new(doc)),
            review_notes: PtrEqArc::from_arc(Arc::from(notes)),
            selection: Some(OfficeActiveSelection {
                anchor: "p8".to_owned(),
                label: "H2: 一、导师预备清单".to_owned(),
                formula_or_raw: None,
                editable: true,
            }),
            ..OfficeUiSnapshot::default()
        };
        assert_eq!(snap.pending_proposal_count(), 1);
        assert_eq!(snap.total_review_item_count(), 2);
        assert!(snap.anchor_has_pending_proposal("p4"));
        assert!(!snap.anchor_has_pending_proposal("p1"));
        assert_eq!(snap.review_note_number_for_anchor("p8"), Some(1));
        assert_eq!(snap.human_selection_scope(), "一、导师预备清单");
    }

    #[test]
    fn read_only_document_downgrades_effective_interaction_mode_to_read() {
        let doc = OfficeDocumentSnapshot {
            session_id: OfficeSessionId::new(),
            workspace_id: None,
            path: Some("macro.xlsm".to_owned()),
            detected_extension: "xlsm".to_owned(),
            engine: OfficeEngineFamily::Xlsx,
            role: OfficeVariantRole::Document,
            access_mode: OfficeAccessMode::ReadOnlyMacroPackage,
            doc_version: "v1".to_owned(),
            fs_revision: None,
            dirty: false,
            can_undo: false,
            can_redo: false,
            can_export_pdf: false,
            summary: OfficeFormatSummary::Xlsx(vibex_core::OfficeXlsxSummary {
                active_sheet_index: 0,
                sheets: Vec::new(),
                defined_name_count: 0,
                unevaluated_formula_count: 0,
            }),
            proposals: Vec::new(),
            font_substitutions: Vec::new(),
        };
        let snap = OfficeUiSnapshot {
            interaction_mode: OfficeInteractionMode::Edit,
            document: Some(PtrEqArc::new(doc)),
            ..OfficeUiSnapshot::default()
        };
        assert_eq!(
            snap.effective_interaction_mode(),
            OfficeInteractionMode::Read
        );
    }

    #[test]
    fn office_theme_resolves_cleanly_in_both_dark_and_light_appearances() {
        let dark = OfficeTheme::from_snapshot(&OfficeUiSnapshot {
            dark_mode: true,
            ..OfficeUiSnapshot::default()
        });
        let light = OfficeTheme::from_snapshot(&OfficeUiSnapshot {
            dark_mode: false,
            ..OfficeUiSnapshot::default()
        });
        assert!(dark.base.dark);
        assert!(!light.base.dark);
        assert_ne!(
            dark.metafile_backdrop_bg(OfficeMetafileBackdrop::Light),
            dark.metafile_backdrop_bg(OfficeMetafileBackdrop::Dark)
        );
    }

    #[test]
    fn selection_clipboard_extracts_tsv_for_xlsx_ranges_and_raw_for_docx() {
        let doc = OfficeDocumentSnapshot {
            session_id: OfficeSessionId::new(),
            workspace_id: None,
            path: Some("orders.xlsx".to_owned()),
            detected_extension: "xlsx".to_owned(),
            engine: OfficeEngineFamily::Xlsx,
            role: OfficeVariantRole::Document,
            access_mode: OfficeAccessMode::Editable,
            doc_version: "v1".to_owned(),
            fs_revision: None,
            dirty: false,
            can_undo: true,
            can_redo: true,
            can_export_pdf: false,
            summary: OfficeFormatSummary::Xlsx(vibex_core::OfficeXlsxSummary {
                active_sheet_index: 0,
                sheets: Vec::new(),
                defined_name_count: 0,
                unevaluated_formula_count: 0,
            }),
            proposals: Vec::new(),
            font_substitutions: Vec::new(),
        };
        let vp = vibex_core::OfficeSheetViewport {
            doc_version: "v1".to_owned(),
            sheet_index: 0,
            sheet_name: "Orders".to_owned(),
            row_start: 0,
            col_start: 0,
            row_count: 10,
            col_count: 4,
            total_rows: 10,
            total_cols: 4,
            frozen_rows: 0,
            frozen_cols: 0,
            column_widths_pt: vec![100.0; 4],
            row_heights_pt: vec![24.0; 10],
            charts: Vec::new(),
            selection_stats: None,
            hidden_rows: Vec::new(),
            hidden_cols: Vec::new(),
            auto_filter_range: None,
            active_column_filter: None,
            cells: vec![
                vibex_core::OfficeViewportCell {
                    row: 0,
                    col: 0,
                    a1: "A1".to_owned(),
                    value_kind: vibex_core::OfficeCellValueKind::Text,
                    display_value: "Item".to_owned(),
                    raw_input: "Item".to_owned(),
                    formula: None,
                    bold: true,
                    italic: false,
                    fill_color: None,
                    text_color: None,
                    horizontal_align: None,
                    merge_span: None,
                    wrap_text: false,
                    has_border: false,
                    underline: false,
                    strikethrough: false,
                    font_size_pt: None,
                    vertical_align: None,
                    hyperlink: None,
                    comment: None,
                    comment_author: None,
                    validation_options: None,
                },
                vibex_core::OfficeViewportCell {
                    row: 0,
                    col: 1,
                    a1: "B1".to_owned(),
                    value_kind: vibex_core::OfficeCellValueKind::Text,
                    display_value: "Qty".to_owned(),
                    raw_input: "Qty".to_owned(),
                    formula: None,
                    bold: true,
                    italic: false,
                    fill_color: None,
                    text_color: None,
                    horizontal_align: None,
                    merge_span: None,
                    wrap_text: false,
                    has_border: false,
                    underline: false,
                    strikethrough: false,
                    font_size_pt: None,
                    vertical_align: None,
                    hyperlink: None,
                    comment: None,
                    comment_author: None,
                    validation_options: None,
                },
                vibex_core::OfficeViewportCell {
                    row: 1,
                    col: 0,
                    a1: "A2".to_owned(),
                    value_kind: vibex_core::OfficeCellValueKind::Text,
                    display_value: "Pen".to_owned(),
                    raw_input: "Pen".to_owned(),
                    formula: None,
                    bold: false,
                    italic: false,
                    fill_color: None,
                    text_color: None,
                    horizontal_align: None,
                    merge_span: None,
                    wrap_text: false,
                    has_border: false,
                    underline: false,
                    strikethrough: false,
                    font_size_pt: None,
                    vertical_align: None,
                    hyperlink: None,
                    comment: None,
                    comment_author: None,
                    validation_options: None,
                },
                vibex_core::OfficeViewportCell {
                    row: 1,
                    col: 1,
                    a1: "B2".to_owned(),
                    value_kind: vibex_core::OfficeCellValueKind::Number,
                    display_value: "42".to_owned(),
                    raw_input: "42".to_owned(),
                    formula: None,
                    bold: false,
                    italic: false,
                    fill_color: None,
                    text_color: None,
                    horizontal_align: None,
                    merge_span: None,
                    wrap_text: false,
                    has_border: false,
                    underline: false,
                    strikethrough: false,
                    font_size_pt: None,
                    vertical_align: None,
                    hyperlink: None,
                    comment: None,
                    comment_author: None,
                    validation_options: None,
                },
            ],
        };
        let snap = OfficeUiSnapshot {
            document: Some(PtrEqArc::new(doc)),
            xlsx_viewport: Some(PtrEqArc::new(vp)),
            selection: Some(OfficeActiveSelection {
                anchor: "Orders!A1:B2".to_owned(),
                label: "A1:B2".to_owned(),
                formula_or_raw: None,
                editable: true,
            }),
            ..OfficeUiSnapshot::default()
        };
        assert_eq!(
            extract_clipboard_text_from_selection(&snap).as_deref(),
            Some("Item\tQty\nPen\t42")
        );
    }

    #[test]
    fn docx_word_stats_counts_cjk_latin_and_table_cells() {
        let blocks = vec![
            vibex_core::OfficeDocxFlowBlock::Paragraph {
                anchor: "p0".to_owned(),
                para_id: None,
                text: "Hello world 你好世界".to_owned(),
                heading_level: Some(1),
                style_id: None,
                alignment: None,
                is_list_item: false,
                bold: true,
                italic: false,
                underline: false,
                strike: false,
                text_color: None,
                highlight_color: None,
                font_size_pt: Some(18),
                line_spacing_pct: None,
                indent_level: 0,
                hyperlink: Some("https://vibex.dev".to_owned()),
                images: Vec::new(),
                note_refs: Vec::new(),
            },
            vibex_core::OfficeDocxFlowBlock::Table {
                anchor: "t0".to_owned(),
                rows: vec![vec![vibex_core::OfficeDocxTableCell {
                    para_anchor: None,
                    text: "Q1 预算".to_owned(),
                    bold: false,
                    fill_color: Some("#DBEAFE".to_owned()),
                    border_preset: Some("all".to_owned()),
                    col_span: 2,
                    v_merge: None,
                }]],
            },
        ];
        let stats = crate::docx_stage::compute_docx_word_stats(&blocks);
        // "Hello" + "world" + 你 + 好 + 世 + 界 + "Q1" + 预 + 算 = 9 words
        assert_eq!(stats.words, 9);
        assert_eq!(stats.reading_minutes, 1);
    }
}
