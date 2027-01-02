//! Native Mobile Office controller bridging `OfficeBackend` (`WebRemoteBackend`)
//! to [`vibex_office_ui::render_office_workbench_with_bridge`] (`compact_mode: true`).
//!
//! Enables high-fidelity single-column DOCX/PPTX/EMF/WMF viewing, virtualized 2D
//! `DataTable` XLSX browsing, inline cell/paragraph/shape editing, `@path#anchor`
//! conversation grounding, and bottom-sheet Agent/Bot proposal review over Remote v2.

use std::{cell::Cell, rc::Rc, sync::Arc};

use futures_util::StreamExt as _;
use vibex_backend::{MutationRequest, OfficeBackend};
use vibex_core::{
    ApplyOfficeEditsRequest, CreateOfficeDocumentRequest, DecideOfficeProposalRequest,
    OfficeContextAnchor, OfficeDocumentSnapshot, OfficeEditRequest, OfficeEngineFamily,
    OfficeFormatSummary, OfficeProposalId, OfficeProposalStatus, OfficeReadContentRequest,
    OfficeRenderTarget, OfficeSessionId, OpenOfficeSessionRequest, ReadOfficeMetafileRequest,
    ReadOfficeOutlineRequest, ReadXlsxViewportRequest, RenderOfficePageRequest,
    RenderOfficeProposalDiffRequest, SaveOfficeDocumentRequest, SearchOfficeDocumentRequest,
    StepOfficeHistoryRequest, UnlockOfficeTemplateRequest, WorkspaceId,
    clamp_xlsx_viewport_dimensions,
};
use vibex_mobile_ui::{copy, screens::files::MobileOfficeBridgeSlot, theme};
use vibex_nsh_ui::NshLocale;
use vibex_office_ui::{
    OfficeActiveSelection, OfficeBridge, OfficeContentPhase, OfficeInteractionMode,
    OfficePreparedMetafile, OfficePreparedProposalDiff, OfficeRenderedPageEntry, OfficeReviewNote,
    OfficeSurfaceMode, OfficeUiCommand, OfficeUiSnapshot, PtrEqArc,
    compute_viewport_selection_stats, parse_a1_cell_zero_based,
};

use crate::session::detach;

const MOBILE_RENDER_SCALE: f32 = 1.35;
const MOBILE_XLSX_ROW_WINDOW: u32 = 120;
const MOBILE_XLSX_COL_WINDOW: u32 = 24;

struct HydratedMobileBundle {
    doc: OfficeDocumentSnapshot,
    outline: Option<vibex_core::OfficeOutlinePage>,
    pages: Vec<OfficeRenderedPageEntry>,
    viewport: Option<vibex_core::OfficeSheetViewport>,
    metafile: Option<OfficePreparedMetafile>,
    selected_proposal_id: Option<OfficeProposalId>,
    proposal_diff: Option<OfficePreparedProposalDiff>,
}

async fn hydrate_mobile_bundle(
    backend: &Arc<dyn OfficeBackend>,
    doc: OfficeDocumentSnapshot,
    active_page: usize,
    active_sheet: usize,
    preferred_proposal: Option<OfficeProposalId>,
) -> HydratedMobileBundle {
    let sid = doc.session_id.clone();
    let outline = if !matches!(
        doc.engine,
        OfficeEngineFamily::Metafile
            | OfficeEngineFamily::VsdxReserved
            | OfficeEngineFamily::LegacyUnsupported
    ) {
        backend
            .read_office_outline(ReadOfficeOutlineRequest {
                session_id: sid.clone(),
                cursor: 0,
                limit: 200,
            })
            .await
            .ok()
    } else {
        None
    };

    let mut pages = Vec::new();
    let mut viewport = None;
    let mut metafile = None;

    match doc.engine {
        OfficeEngineFamily::Docx => {
            for idx in [0usize, active_page.max(1)] {
                if let Ok(img) = backend
                    .render_office_page(RenderOfficePageRequest {
                        session_id: sid.clone(),
                        target: OfficeRenderTarget::DocxPage { page_index: idx },
                        scale: MOBILE_RENDER_SCALE,
                    })
                    .await
                    && !pages
                        .iter()
                        .any(|p: &OfficeRenderedPageEntry| p.index == idx)
                {
                    pages.push(OfficeRenderedPageEntry::from_rendered(idx, &img));
                }
            }
        }
        OfficeEngineFamily::Pptx => {
            let total = match &doc.summary {
                OfficeFormatSummary::Pptx(p) => p.slide_count,
                _ => 1,
            };
            for idx in 0..total.min(8) {
                if let Ok(img) = backend
                    .render_office_page(RenderOfficePageRequest {
                        session_id: sid.clone(),
                        target: OfficeRenderTarget::PptxSlide { slide_index: idx },
                        scale: MOBILE_RENDER_SCALE,
                    })
                    .await
                {
                    pages.push(OfficeRenderedPageEntry::from_rendered(idx, &img));
                }
            }
            if active_page >= 8
                && active_page < total
                && let Ok(img) = backend
                    .render_office_page(RenderOfficePageRequest {
                        session_id: sid.clone(),
                        target: OfficeRenderTarget::PptxSlide {
                            slide_index: active_page,
                        },
                        scale: MOBILE_RENDER_SCALE,
                    })
                    .await
            {
                pages.push(OfficeRenderedPageEntry::from_rendered(active_page, &img));
            }
        }
        OfficeEngineFamily::Xlsx | OfficeEngineFamily::OdsReadOnly => {
            let (row_count, col_count) =
                clamp_xlsx_viewport_dimensions(MOBILE_XLSX_ROW_WINDOW, MOBILE_XLSX_COL_WINDOW);
            viewport = backend
                .read_xlsx_viewport(ReadXlsxViewportRequest {
                    session_id: sid.clone(),
                    sheet_index: active_sheet,
                    row_start: 0,
                    col_start: 0,
                    row_count,
                    col_count,
                    selection_range_a1: None,
                })
                .await
                .ok();
        }
        OfficeEngineFamily::Metafile => {
            metafile = backend
                .read_office_metafile(ReadOfficeMetafileRequest {
                    session_id: sid.clone(),
                })
                .await
                .ok()
                .map(|m| OfficePreparedMetafile::from_payload(&m));
        }
        OfficeEngineFamily::VsdxReserved | OfficeEngineFamily::LegacyUnsupported => {}
    }

    let selected_proposal_id = preferred_proposal
        .filter(|id| doc.proposals.iter().any(|p| &p.proposal_id == id))
        .or_else(|| {
            doc.proposals
                .iter()
                .find(|p| p.status == OfficeProposalStatus::Pending)
                .map(|p| p.proposal_id.clone())
        });

    let proposal_diff = if let Some(ref pid) = selected_proposal_id {
        let target = match doc.engine {
            OfficeEngineFamily::Docx => Some(OfficeRenderTarget::DocxPage {
                page_index: active_page,
            }),
            OfficeEngineFamily::Pptx => Some(OfficeRenderTarget::PptxSlide {
                slide_index: active_page,
            }),
            OfficeEngineFamily::Xlsx => Some(OfficeRenderTarget::XlsxSheetUsedRange {
                sheet_index: active_sheet,
            }),
            _ => None,
        };
        if let Some(target) = target {
            backend
                .render_office_proposal_diff(RenderOfficeProposalDiffRequest {
                    session_id: sid,
                    proposal_id: pid.clone(),
                    target,
                    scale: MOBILE_RENDER_SCALE,
                })
                .await
                .ok()
                .map(|d| OfficePreparedProposalDiff::from_render(&d))
        } else {
            None
        }
    } else {
        None
    };

    HydratedMobileBundle {
        doc,
        outline,
        pages,
        viewport,
        metafile,
        selected_proposal_id,
        proposal_diff,
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn_mobile_office_controller(
    office_backend: Arc<dyn OfficeBackend>,
    workspace_id: WorkspaceId,
    relative_path: String,
    display_title: String,
    run_id: u64,
    file_read_run: Rc<Cell<u64>>,
    alive: Rc<Cell<bool>>,
    on_quote_to_composer: Rc<dyn Fn(String)>,
) -> MobileOfficeBridgeSlot {
    let locale = NshLocale::from_shared(copy::language().locale());
    let dark_mode = theme::background().l < 0.5;

    let initial = Arc::new(OfficeUiSnapshot {
        revision: 1,
        locale,
        dark_mode,
        compact_mode: true,
        navigator_open: false,
        mode: OfficeSurfaceMode::Workbench,
        phase: OfficeContentPhase::Loading,
        display_title,
        relative_path: Some(relative_path.clone()),
        system_open_available: false,
        busy: true,
        ..OfficeUiSnapshot::default()
    });

    let (bridge, mut cmd_rx) = OfficeBridge::new(initial);
    let bridge_slot = MobileOfficeBridgeSlot(Arc::clone(&bridge));

    detach(async move {
        let mut state = (*bridge.latest_snapshot()).clone();
        let mut active_session: Option<OfficeSessionId> = None;
        let mut next_note_id: u32 = 1;
        let mut reveal_serial: u64 = 0;

        let open_backend = Arc::clone(&office_backend);
        let open_ws = workspace_id.clone();
        let open_path = relative_path.clone();
        let initial_res = crate::runtime::handle()
            .spawn(async move {
                let doc = open_backend
                    .open_office_session(OpenOfficeSessionRequest {
                        workspace_id: Some(open_ws),
                        path: open_path,
                        instantiate_from_template: false,
                    })
                    .await?;
                Ok::<HydratedMobileBundle, vibex_backend::BackendError>(
                    hydrate_mobile_bundle(&open_backend, doc, 0, 0, None).await,
                )
            })
            .await;

        if !alive.get() || file_read_run.get() != run_id {
            if let Ok(Ok(bundle)) = initial_res {
                let close_b = Arc::clone(&office_backend);
                let sid = bundle.doc.session_id;
                let _ = crate::runtime::handle()
                    .spawn(async move { close_b.close_office_session(sid).await })
                    .await;
            }
            return;
        }

        state.busy = false;
        match initial_res {
            Ok(Ok(bundle)) => {
                active_session = Some(bundle.doc.session_id.clone());
                apply_mobile_bundle(&mut state, bundle);
                state.phase = OfficeContentPhase::Ready;
            }
            Ok(Err(err)) => {
                state.phase = OfficeContentPhase::Error {
                    code: err.code,
                    message: err.message,
                };
            }
            Err(err) => {
                state.phase = OfficeContentPhase::Error {
                    code: "mobile_office_join_error".to_owned(),
                    message: err.to_string(),
                };
            }
        }
        push_next(&bridge, &mut state);

        while let Some(cmd) = cmd_rx.next().await {
            if !alive.get() || file_read_run.get() != run_id {
                break;
            }
            state.locale = NshLocale::from_shared(copy::language().locale());
            state.dark_mode = theme::background().l < 0.5;

            match cmd {
                OfficeUiCommand::SetInteractionMode(mode) => {
                    state.interaction_mode = mode;
                    state.review_drawer_open = mode == OfficeInteractionMode::Review;
                    push_next(&bridge, &mut state);
                }
                OfficeUiCommand::SetDocxLayout(layout) => {
                    state.docx_layout = layout;
                    push_next(&bridge, &mut state);
                }
                OfficeUiCommand::SetPptxLayout(layout) => {
                    state.pptx_layout = layout;
                    push_next(&bridge, &mut state);
                }
                OfficeUiCommand::SetReviewFilter(filter) => {
                    state.review_filter = filter;
                    push_next(&bridge, &mut state);
                }
                OfficeUiCommand::AddReviewNote {
                    anchor,
                    target_label,
                    text,
                } => {
                    let trimmed = text.trim().to_owned();
                    if !trimmed.is_empty() {
                        let id = next_note_id;
                        next_note_id = next_note_id.saturating_add(1);
                        let mut notes = state.review_notes.to_vec();
                        notes.push(OfficeReviewNote {
                            id,
                            anchor,
                            target_label,
                            text: trimmed,
                            page_or_slide: Some(state.active_page_or_slide),
                            sheet_index: Some(state.active_sheet_index),
                        });
                        state.review_notes = PtrEqArc::from_arc(Arc::from(notes));
                        state.review_drawer_open = true;
                        push_next(&bridge, &mut state);
                    }
                }
                OfficeUiCommand::RemoveReviewNote(note_id) => {
                    let mut notes = state.review_notes.to_vec();
                    notes.retain(|n| n.id != note_id);
                    state.review_notes = PtrEqArc::from_arc(Arc::from(notes));
                    push_next(&bridge, &mut state);
                }
                OfficeUiCommand::DispatchReviewNotesToChat {
                    summary_instruction,
                } => {
                    if !state.review_notes.is_empty() {
                        let mut lines = Vec::new();
                        if let Some(intro) = summary_instruction.filter(|s| !s.trim().is_empty()) {
                            lines.push(intro);
                        } else {
                            lines.push(
                                state
                                    .locale
                                    .tr(
                                        "Please address these anchored review notes as lossless Office edit proposals:",
                                        "请根据以下锚定审阅批注为当前文档生成无损修改提案：",
                                        "請根據以下錨定審閱註解為目前文件產生無損修改提案：",
                                    )
                                    .to_owned(),
                            );
                        }
                        for (idx, note) in state.review_notes.iter().enumerate() {
                            let chip = OfficeContextAnchor {
                                path: relative_path.clone(),
                                anchor: Some(note.anchor.clone()),
                            }
                            .format_chip();
                            lines.push(format!(
                                "{}. {} ({}) — {}",
                                idx + 1,
                                chip,
                                note.target_label,
                                note.text
                            ));
                        }
                        on_quote_to_composer(lines.join("\n"));
                    }
                }
                OfficeUiCommand::ToggleNavigator => {
                    state.navigator_open = !state.navigator_open;
                    push_next(&bridge, &mut state);
                }
                OfficeUiCommand::ToggleReviewDrawer => {
                    state.review_drawer_open = !state.review_drawer_open;
                    push_next(&bridge, &mut state);
                }
                OfficeUiCommand::ToggleSpeakerNotes => {
                    state.speaker_notes_open = !state.speaker_notes_open;
                    push_next(&bridge, &mut state);
                }
                OfficeUiCommand::ToggleFormFillHighlight => {
                    state.form_fill_highlight = !state.form_fill_highlight;
                    push_next(&bridge, &mut state);
                }
                OfficeUiCommand::SetFindOpen(open) => {
                    state.find_open = open;
                    if !open {
                        state.search_results = None;
                    }
                    push_next(&bridge, &mut state);
                }
                OfficeUiCommand::SearchQueryChanged(query) => {
                    state.search_query = query.clone();
                    state.active_search_hit = 0;
                    push_next(&bridge, &mut state);
                    let trimmed = query.trim().to_owned();
                    if let Some(sid) = active_session.clone()
                        && !trimmed.is_empty()
                    {
                        let b = Arc::clone(&office_backend);
                        if let Ok(Ok(res)) = crate::runtime::handle()
                            .spawn(async move {
                                b.search_office_document(SearchOfficeDocumentRequest {
                                    session_id: sid,
                                    query: trimmed,
                                    case_sensitive: false,
                                    limit: 60,
                                })
                                .await
                            })
                            .await
                        {
                            state.search_results = Some(PtrEqArc::new(res));
                            push_next(&bridge, &mut state);
                        }
                    }
                }
                OfficeUiCommand::StepSearchHit { forward } => {
                    let count = state
                        .search_results
                        .as_ref()
                        .map(|s| s.hits.len())
                        .unwrap_or(0);
                    if count > 0 {
                        state.active_search_hit = if forward {
                            (state.active_search_hit + 1) % count
                        } else if state.active_search_hit == 0 {
                            count - 1
                        } else {
                            state.active_search_hit - 1
                        };
                        if let Some(hit) = state
                            .search_results
                            .as_ref()
                            .and_then(|s| s.hits.get(state.active_search_hit))
                        {
                            state.selection = Some(OfficeActiveSelection {
                                anchor: hit.anchor.clone(),
                                label: hit.excerpt.clone(),
                                formula_or_raw: Some(hit.excerpt.clone()),
                                editable: state
                                    .document
                                    .as_ref()
                                    .is_some_and(|d| d.access_mode.allows_in_place_save()),
                            });
                        }
                        push_next(&bridge, &mut state);
                    }
                }
                OfficeUiCommand::SetZoomPercent(z) => {
                    state.zoom_percent = z.clamp(50, 300);
                    push_next(&bridge, &mut state);
                }
                OfficeUiCommand::FitZoomWidth => {
                    state.zoom_percent = 100;
                    push_next(&bridge, &mut state);
                }
                OfficeUiCommand::FitZoomPage => {
                    state.zoom_percent = 85;
                    push_next(&bridge, &mut state);
                }
                OfficeUiCommand::SelectPageOrSlide(idx) => {
                    state.active_page_or_slide = idx;
                    if !state.rendered_pages.iter().any(|p| p.index == idx)
                        && let (Some(sid), Some(doc)) =
                            (active_session.clone(), state.document.as_ref())
                    {
                        let target = match doc.engine {
                            OfficeEngineFamily::Docx => {
                                Some(OfficeRenderTarget::DocxPage { page_index: idx })
                            }
                            OfficeEngineFamily::Pptx => {
                                Some(OfficeRenderTarget::PptxSlide { slide_index: idx })
                            }
                            _ => None,
                        };
                        if let Some(target) = target {
                            let b = Arc::clone(&office_backend);
                            if let Ok(Ok(img)) = crate::runtime::handle()
                                .spawn(async move {
                                    b.render_office_page(RenderOfficePageRequest {
                                        session_id: sid,
                                        target,
                                        scale: MOBILE_RENDER_SCALE,
                                    })
                                    .await
                                })
                                .await
                            {
                                let mut next_pages = state.rendered_pages.to_vec();
                                next_pages.push(OfficeRenderedPageEntry::from_rendered(idx, &img));
                                next_pages.sort_by_key(|p| p.index);
                                state.rendered_pages = PtrEqArc::from_arc(Arc::from(next_pages));
                            }
                        }
                    }
                    push_next(&bridge, &mut state);
                }
                OfficeUiCommand::SelectSheet(sheet_idx) => {
                    state.active_sheet_index = sheet_idx;
                    if let Some(sid) = active_session.clone() {
                        let b = Arc::clone(&office_backend);
                        let (row_count, col_count) = clamp_xlsx_viewport_dimensions(
                            MOBILE_XLSX_ROW_WINDOW,
                            MOBILE_XLSX_COL_WINDOW,
                        );
                        if let Ok(Ok(vp)) = crate::runtime::handle()
                            .spawn(async move {
                                b.read_xlsx_viewport(ReadXlsxViewportRequest {
                                    session_id: sid,
                                    sheet_index: sheet_idx,
                                    row_start: 0,
                                    col_start: 0,
                                    row_count,
                                    col_count,
                                    selection_range_a1: None,
                                })
                                .await
                            })
                            .await
                        {
                            state.xlsx_viewport = Some(PtrEqArc::new(vp));
                        }
                    }
                    push_next(&bridge, &mut state);
                }
                OfficeUiCommand::SheetViewportChanged {
                    sheet_index,
                    row_start,
                    col_start,
                    row_count,
                    col_count,
                } => {
                    let (cur_row_start, cur_col_start) = state
                        .xlsx_viewport
                        .as_ref()
                        .map(|v| (v.row_start, v.col_start))
                        .unwrap_or((0, 0));
                    if (sheet_index != state.active_sheet_index
                        || row_start.abs_diff(cur_row_start) >= 18
                        || col_start.abs_diff(cur_col_start) >= 6)
                        && let Some(sid) = active_session.clone()
                    {
                        let b = Arc::clone(&office_backend);
                        let sel = state.selection.as_ref().map(|s| s.anchor.clone());
                        let (clamped_rows, clamped_cols) = clamp_xlsx_viewport_dimensions(
                            row_count.max(MOBILE_XLSX_ROW_WINDOW),
                            col_count.max(MOBILE_XLSX_COL_WINDOW),
                        );
                        if let Ok(Ok(mut vp)) = crate::runtime::handle()
                            .spawn(async move {
                                b.read_xlsx_viewport(ReadXlsxViewportRequest {
                                    session_id: sid,
                                    sheet_index,
                                    row_start,
                                    col_start,
                                    row_count: clamped_rows,
                                    col_count: clamped_cols,
                                    selection_range_a1: sel,
                                })
                                .await
                            })
                            .await
                        {
                            if vp.selection_stats.is_none()
                                && let Some(sel) = state.selection.as_ref()
                            {
                                vp.selection_stats =
                                    compute_viewport_selection_stats(&vp, &sel.anchor);
                            }
                            state.xlsx_viewport = Some(PtrEqArc::new(vp));
                            push_next(&bridge, &mut state);
                        }
                    }
                }
                OfficeUiCommand::SelectOutlineAnchor(anchor) => {
                    let outline_item = state
                        .outline
                        .as_ref()
                        .and_then(|o| o.items.iter().find(|it| it.anchor == anchor))
                        .cloned();
                    let editable = state
                        .document
                        .as_ref()
                        .is_some_and(|d| d.access_mode.allows_in_place_save());
                    state.selection = Some(OfficeActiveSelection {
                        anchor: anchor.clone(),
                        label: outline_item
                            .as_ref()
                            .map(|i| i.label.clone())
                            .unwrap_or_else(|| anchor.clone()),
                        formula_or_raw: outline_item.and_then(|i| i.excerpt),
                        editable,
                    });
                    reveal_serial = reveal_serial.wrapping_add(1).max(1);
                    state.reveal_request = Some((reveal_serial, anchor));
                    push_next(&bridge, &mut state);
                }
                OfficeUiCommand::SelectAnchor {
                    anchor,
                    label,
                    formula_or_raw,
                    editable,
                } => {
                    let is_xlsx = state.document.as_ref().is_some_and(|d| {
                        matches!(
                            d.engine,
                            OfficeEngineFamily::Xlsx | OfficeEngineFamily::OdsReadOnly
                        )
                    });
                    let mut raw = formula_or_raw.or_else(|| {
                        state
                            .outline
                            .as_ref()
                            .and_then(|o| o.items.iter().find(|it| it.anchor == anchor))
                            .and_then(|it| it.excerpt.clone())
                    });
                    if is_xlsx {
                        if let Some(vp_arc) = state.xlsx_viewport.as_ref()
                            && let Some(stats) = compute_viewport_selection_stats(vp_arc, &anchor)
                        {
                            let mut next_vp = (**vp_arc).clone();
                            next_vp.selection_stats = Some(stats);
                            state.xlsx_viewport = Some(PtrEqArc::new(next_vp));
                        }
                    } else if raw.is_none()
                        && editable
                        && let Some(sid) = active_session.clone()
                    {
                        let b = Arc::clone(&office_backend);
                        let a_req = anchor.clone();
                        if let Ok(Ok(content)) = crate::runtime::handle()
                            .spawn(async move {
                                b.read_office_content(OfficeReadContentRequest {
                                    session_id: sid,
                                    anchor: Some(a_req),
                                    max_chars: Some(4096),
                                })
                                .await
                            })
                            .await
                        {
                            raw = Some(content.content);
                        }
                    }
                    state.selection = Some(OfficeActiveSelection {
                        anchor,
                        label,
                        formula_or_raw: raw,
                        editable,
                    });
                    push_next(&bridge, &mut state);
                }
                OfficeUiCommand::ClearSelection => {
                    state.selection = None;
                    push_next(&bridge, &mut state);
                }
                OfficeUiCommand::QuoteSelectionToChat { anchor } => {
                    let chip = OfficeContextAnchor {
                        path: relative_path.clone(),
                        anchor: Some(anchor),
                    }
                    .format_chip();
                    on_quote_to_composer(chip);
                }
                OfficeUiCommand::AskAgentToEdit {
                    anchor,
                    instruction,
                } => {
                    let chip = OfficeContextAnchor {
                        path: relative_path.clone(),
                        anchor: Some(anchor),
                    }
                    .format_chip();
                    on_quote_to_composer(format!("{chip}\n{instruction}"));
                }
                OfficeUiCommand::SelectProposal(pid) => {
                    state.selected_proposal_id = Some(pid.clone());
                    if let (Some(sid), Some(doc)) =
                        (active_session.clone(), state.document.as_ref())
                    {
                        let target = match doc.engine {
                            OfficeEngineFamily::Docx => Some(OfficeRenderTarget::DocxPage {
                                page_index: state.active_page_or_slide,
                            }),
                            OfficeEngineFamily::Pptx => Some(OfficeRenderTarget::PptxSlide {
                                slide_index: state.active_page_or_slide,
                            }),
                            OfficeEngineFamily::Xlsx => {
                                Some(OfficeRenderTarget::XlsxSheetUsedRange {
                                    sheet_index: state.active_sheet_index,
                                })
                            }
                            _ => None,
                        };
                        if let Some(target) = target {
                            let b = Arc::clone(&office_backend);
                            if let Ok(Ok(diff)) = crate::runtime::handle()
                                .spawn(async move {
                                    b.render_office_proposal_diff(RenderOfficeProposalDiffRequest {
                                        session_id: sid,
                                        proposal_id: pid,
                                        target,
                                        scale: MOBILE_RENDER_SCALE,
                                    })
                                    .await
                                })
                                .await
                            {
                                state.active_proposal_diff = Some(PtrEqArc::new(
                                    OfficePreparedProposalDiff::from_render(&diff),
                                ));
                            }
                        }
                    }
                    push_next(&bridge, &mut state);
                }
                OfficeUiCommand::DecideProposal {
                    proposal_id,
                    decision,
                } => {
                    if let Some(sid) = active_session.clone() {
                        state.busy = true;
                        push_next(&bridge, &mut state);
                        let b = Arc::clone(&office_backend);
                        let page = state.active_page_or_slide;
                        let sheet = state.active_sheet_index;
                        let outcome = crate::runtime::handle()
                            .spawn(async move {
                                let doc = b
                                    .decide_office_proposal(MutationRequest::new(
                                        DecideOfficeProposalRequest {
                                            session_id: sid,
                                            proposal_id,
                                            decision,
                                        },
                                    ))
                                    .await?;
                                Ok::<HydratedMobileBundle, vibex_backend::BackendError>(
                                    hydrate_mobile_bundle(&b, doc, page, sheet, None).await,
                                )
                            })
                            .await;
                        state.busy = false;
                        if let Ok(Ok(bundle)) = outcome {
                            apply_mobile_bundle(&mut state, bundle);
                        }
                        push_next(&bridge, &mut state);
                    }
                }
                OfficeUiCommand::ApplyEdits(operations) => {
                    if let (Some(sid), Some(ver)) = (
                        active_session.clone(),
                        state.document.as_ref().map(|d| d.doc_version.clone()),
                    ) {
                        state.busy = true;
                        state.edit_refusal = None;
                        push_next(&bridge, &mut state);
                        let b = Arc::clone(&office_backend);
                        let page = state.active_page_or_slide;
                        let sheet = state.active_sheet_index;
                        let pref = state.selected_proposal_id.clone();
                        let res = crate::runtime::handle()
                            .spawn(async move {
                                let out = b
                                    .apply_office_edits(MutationRequest::new(
                                        ApplyOfficeEditsRequest {
                                            session_id: sid.clone(),
                                            edit: OfficeEditRequest {
                                                expect_version: ver,
                                                operations,
                                            },
                                        },
                                    ))
                                    .await?;
                                let bundle = if out.applied {
                                    if let Ok(doc) = b.get_office_session(sid).await {
                                        Some(
                                            hydrate_mobile_bundle(&b, doc, page, sheet, pref).await,
                                        )
                                    } else {
                                        None
                                    }
                                } else {
                                    None
                                };
                                Ok::<_, vibex_backend::BackendError>((out, bundle))
                            })
                            .await;
                        state.busy = false;
                        if let Ok(Ok((out, maybe_bundle))) = res {
                            if let Some(refusal) = out.refusal {
                                state.edit_refusal = Some(refusal);
                            } else if let Some(bundle) = maybe_bundle {
                                apply_mobile_bundle(&mut state, bundle);
                            }
                        }
                        push_next(&bridge, &mut state);
                    }
                }
                OfficeUiCommand::Undo | OfficeUiCommand::Redo => {
                    let redo = matches!(cmd, OfficeUiCommand::Redo);
                    if let Some(sid) = active_session.clone() {
                        state.busy = true;
                        push_next(&bridge, &mut state);
                        let b = Arc::clone(&office_backend);
                        let page = state.active_page_or_slide;
                        let sheet = state.active_sheet_index;
                        let pref = state.selected_proposal_id.clone();
                        let res = crate::runtime::handle()
                            .spawn(async move {
                                let doc = b
                                    .step_office_history(MutationRequest::new(
                                        StepOfficeHistoryRequest {
                                            session_id: sid,
                                            redo,
                                        },
                                    ))
                                    .await?;
                                Ok::<HydratedMobileBundle, vibex_backend::BackendError>(
                                    hydrate_mobile_bundle(&b, doc, page, sheet, pref).await,
                                )
                            })
                            .await;
                        state.busy = false;
                        if let Ok(Ok(bundle)) = res {
                            apply_mobile_bundle(&mut state, bundle);
                        }
                        push_next(&bridge, &mut state);
                    }
                }
                OfficeUiCommand::Save => {
                    if let Some(sid) = active_session.clone() {
                        state.busy = true;
                        push_next(&bridge, &mut state);
                        let expected_fs =
                            state.document.as_ref().and_then(|d| d.fs_revision.clone());
                        let b = Arc::clone(&office_backend);
                        let res = crate::runtime::handle()
                            .spawn(async move {
                                b.save_office_document(MutationRequest::new(
                                    SaveOfficeDocumentRequest {
                                        session_id: sid,
                                        target_path: None,
                                        expected_fs_revision: expected_fs,
                                    },
                                ))
                                .await
                            })
                            .await;
                        state.busy = false;
                        if let Ok(Ok(receipt)) = res
                            && let Some(doc_arc) = state.document.as_ref()
                        {
                            let mut next_doc = (**doc_arc).clone();
                            next_doc.dirty = false;
                            next_doc.doc_version = receipt.doc_version;
                            next_doc.fs_revision = receipt.fs_revision;
                            state.document = Some(PtrEqArc::new(next_doc));
                        }
                        push_next(&bridge, &mut state);
                    }
                }
                OfficeUiCommand::UnlockTemplateInPlace => {
                    if let Some(sid) = active_session.clone() {
                        let b = Arc::clone(&office_backend);
                        if let Ok(Ok(doc)) = crate::runtime::handle()
                            .spawn(async move {
                                b.unlock_office_template(MutationRequest::new(
                                    UnlockOfficeTemplateRequest { session_id: sid },
                                ))
                                .await
                            })
                            .await
                        {
                            state.document = Some(PtrEqArc::new(doc));
                            push_next(&bridge, &mut state);
                        }
                    }
                }
                OfficeUiCommand::CreateBlankDocument(kind) => {
                    state.busy = true;
                    push_next(&bridge, &mut state);
                    let prev_sid = active_session.take();
                    let b = Arc::clone(&office_backend);
                    let ws = workspace_id.clone();
                    let res = crate::runtime::handle()
                        .spawn(async move {
                            if let Some(old) = prev_sid {
                                let _ = b.close_office_session(old).await;
                            }
                            let doc = b
                                .create_office_document(CreateOfficeDocumentRequest {
                                    workspace_id: Some(ws),
                                    kind,
                                    template_path: None,
                                })
                                .await?;
                            Ok::<HydratedMobileBundle, vibex_backend::BackendError>(
                                hydrate_mobile_bundle(&b, doc, 0, 0, None).await,
                            )
                        })
                        .await;
                    state.busy = false;
                    if let Ok(Ok(bundle)) = res {
                        active_session = Some(bundle.doc.session_id.clone());
                        apply_mobile_bundle(&mut state, bundle);
                        state.phase = OfficeContentPhase::Ready;
                    }
                    push_next(&bridge, &mut state);
                }
                OfficeUiCommand::JumpToCellOrRange(raw) => {
                    let trimmed = raw.trim().to_ascii_uppercase();
                    if !trimmed.is_empty()
                        && let Some(sid) = active_session.clone()
                    {
                        let sheet_idx = state.active_sheet_index;
                        let sheet_name = state
                            .xlsx_viewport
                            .as_ref()
                            .map(|v| v.sheet_name.clone())
                            .unwrap_or_else(|| "Sheet1".to_owned());
                        let anchor = format!("{sheet_name}!{trimmed}");
                        state.selection = Some(OfficeActiveSelection {
                            anchor: anchor.clone(),
                            label: anchor.clone(),
                            formula_or_raw: None,
                            editable: state
                                .document
                                .as_ref()
                                .is_some_and(|d| d.access_mode.allows_in_place_save()),
                        });
                        let (r0, c0) =
                            parse_a1_cell_zero_based(trimmed.split(':').next().unwrap_or(&trimmed))
                                .unwrap_or((0, 0));
                        let b = Arc::clone(&office_backend);
                        let (row_count, col_count) = clamp_xlsx_viewport_dimensions(
                            MOBILE_XLSX_ROW_WINDOW,
                            MOBILE_XLSX_COL_WINDOW,
                        );
                        if let Ok(Ok(vp)) = crate::runtime::handle()
                            .spawn(async move {
                                b.read_xlsx_viewport(ReadXlsxViewportRequest {
                                    session_id: sid,
                                    sheet_index: sheet_idx,
                                    row_start: r0.saturating_sub(4),
                                    col_start: c0.saturating_sub(3),
                                    row_count,
                                    col_count,
                                    selection_range_a1: Some(anchor),
                                })
                                .await
                            })
                            .await
                        {
                            state.xlsx_viewport = Some(PtrEqArc::new(vp));
                        }
                        push_next(&bridge, &mut state);
                    }
                }
                OfficeUiCommand::StepFormField { forward } => {
                    if let Some(outline) = state.outline.as_ref() {
                        let controls: Vec<(String, String, Option<String>)> = outline
                            .items
                            .iter()
                            .filter(|n| n.anchor.starts_with("sdt:"))
                            .map(|n| (n.anchor.clone(), n.label.clone(), n.excerpt.clone()))
                            .collect();
                        if !controls.is_empty() {
                            let cur = state.selection.as_ref().and_then(|sel| {
                                controls.iter().position(|(a, _, _)| a == &sel.anchor)
                            });
                            let next = match cur {
                                Some(i) if forward => (i + 1) % controls.len(),
                                Some(0) => controls.len() - 1,
                                Some(i) => i - 1,
                                None => 0,
                            };
                            let (anchor, label, excerpt) = controls[next].clone();
                            state.selection = Some(OfficeActiveSelection {
                                anchor,
                                label,
                                formula_or_raw: excerpt,
                                editable: true,
                            });
                            push_next(&bridge, &mut state);
                        }
                    }
                }
                OfficeUiCommand::SetMetafileBackdrop(bg) => {
                    state.metafile_backdrop = bg;
                    push_next(&bridge, &mut state);
                }
                OfficeUiCommand::DismissEditRefusal => {
                    state.edit_refusal = None;
                    push_next(&bridge, &mut state);
                }
                OfficeUiCommand::DismissNotice | OfficeUiCommand::KeepCurrentChanges => {
                    state.status_notice = None;
                    state.external_disk_conflict = false;
                    push_next(&bridge, &mut state);
                }
                _ => {}
            }
        }

        if let Some(sid) = active_session.take() {
            let _ = crate::runtime::handle()
                .spawn(async move { office_backend.close_office_session(sid).await })
                .await;
        }
    });

    bridge_slot
}

fn apply_mobile_bundle(state: &mut OfficeUiSnapshot, bundle: HydratedMobileBundle) {
    let has_pending = bundle
        .doc
        .proposals
        .iter()
        .any(|p| p.status == OfficeProposalStatus::Pending);
    state.document = Some(PtrEqArc::new(bundle.doc));
    state.outline = bundle.outline.map(PtrEqArc::new);
    state.rendered_pages = PtrEqArc::from_arc(Arc::from(bundle.pages));
    state.xlsx_viewport = bundle.viewport.map(PtrEqArc::new);
    state.metafile = bundle.metafile.map(PtrEqArc::new);
    state.selected_proposal_id = bundle.selected_proposal_id;
    state.active_proposal_diff = bundle.proposal_diff.map(PtrEqArc::new);
    if has_pending {
        state.review_drawer_open = true;
    }
}

fn push_next(bridge: &OfficeBridge, state: &mut OfficeUiSnapshot) {
    state.locale = NshLocale::from_shared(copy::language().locale());
    state.dark_mode = theme::background().l < 0.5;
    state.revision = state.revision.saturating_add(1);
    bridge.push_snapshot(Arc::new(state.clone()));
}
