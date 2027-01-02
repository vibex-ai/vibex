//! Native Mobile Paged PDF controller bridging `PdfBackend` (`WebRemoteBackend`)
//! to [`vibex_mobile_ui::pdf_viewer::render_mobile_pdf_viewer`].
//!
//! Opens a bounded remote PDF session on the paired `DesktopRuntime` (reusing
//! supervised PDFium), renders individual pages on demand with a small LRU
//! data-URI cache (`<= 6` pages) plus +1 next-page prefetch, and supports
//! `@path#p=N` conversation grounding.

use std::{cell::Cell, collections::VecDeque, rc::Rc, sync::Arc};

use base64::Engine as _;
use futures_util::StreamExt as _;
use vibex_backend::PdfBackend;
use vibex_core::{
    DEFAULT_PDF_TARGET_WIDTH_PX, OpenPdfSessionRequest, PdfDocumentSnapshot, PdfSessionId,
    RenderPdfPageRequest, WorkspaceId, clamp_pdf_target_width_px,
};
use vibex_mobile_ui::{
    copy,
    pdf_viewer::{
        MobilePdfBridge, MobilePdfCommand, MobilePdfUiSnapshot, clamp_mobile_pdf_page,
        clamp_mobile_pdf_zoom, format_pdf_page_quote,
    },
    screens::files::MobilePdfBridgeSlot,
    theme,
};
use vibex_nsh_ui::{NshLocale, PtrEqArc};

use crate::session::detach;

const MOBILE_PDF_PAGE_CACHE_LIMIT: usize = 6;

struct CachedPdfPageUri {
    page_index: usize,
    width_px: u16,
    uri: PtrEqArc<String>,
    width_pt: f32,
    height_pt: f32,
}

fn target_width_for_zoom(zoom_percent: u16) -> u16 {
    let scaled = ((u32::from(DEFAULT_PDF_TARGET_WIDTH_PX) * u32::from(zoom_percent)) / 100)
        .min(u32::from(u16::MAX)) as u16;
    clamp_pdf_target_width_px(Some(scaled))
}

fn push_snapshot(bridge: &MobilePdfBridge, state: &mut MobilePdfUiSnapshot) {
    state.locale = NshLocale::from_shared(copy::language().locale());
    state.dark_mode = theme::background().l < 0.5;
    state.revision = state.revision.saturating_add(1);
    bridge.push_snapshot(Arc::new(state.clone()));
}

async fn render_or_cached_page(
    backend: &Arc<dyn PdfBackend>,
    session_id: &PdfSessionId,
    page_index: usize,
    width_px: u16,
    cache: &mut VecDeque<CachedPdfPageUri>,
) -> Result<(PtrEqArc<String>, f32, f32), vibex_backend::BackendError> {
    if let Some(pos) = cache
        .iter()
        .position(|e| e.page_index == page_index && e.width_px == width_px)
    {
        let entry = cache.remove(pos).expect("cached entry must exist");
        let out = (Arc::clone(&entry.uri.0), entry.width_pt, entry.height_pt);
        cache.push_back(entry);
        return Ok((PtrEqArc::from_arc(out.0), out.1, out.2));
    }

    let backend_clone = Arc::clone(backend);
    let sid = session_id.clone();
    let rendered = crate::runtime::handle()
        .spawn(async move {
            backend_clone
                .render_pdf_page(RenderPdfPageRequest {
                    session_id: sid,
                    page_index,
                    target_width_px: Some(width_px),
                })
                .await
        })
        .await
        .map_err(|err| {
            vibex_backend::BackendError::failed("pdf_render_join_error", err.to_string())
        })??;

    let encoded = base64::engine::general_purpose::STANDARD.encode(&rendered.png_bytes);
    let uri = PtrEqArc::new(format!("data:image/png;base64,{encoded}"));
    let width_pt = rendered.page_width_pt;
    let height_pt = rendered.page_height_pt;

    if cache.len() >= MOBILE_PDF_PAGE_CACHE_LIMIT {
        cache.pop_front();
    }
    cache.push_back(CachedPdfPageUri {
        page_index,
        width_px,
        uri: uri.clone(),
        width_pt,
        height_pt,
    });
    Ok((uri, width_pt, height_pt))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn_mobile_pdf_controller(
    pdf_backend: Arc<dyn PdfBackend>,
    workspace_id: WorkspaceId,
    relative_path: String,
    display_title: String,
    run_id: u64,
    file_read_run: Rc<Cell<u64>>,
    alive: Rc<Cell<bool>>,
    on_quote_to_composer: Rc<dyn Fn(String)>,
) -> MobilePdfBridgeSlot {
    let locale = NshLocale::from_shared(copy::language().locale());
    let dark_mode = theme::background().l < 0.5;

    let initial = Arc::new(MobilePdfUiSnapshot {
        revision: 1,
        locale,
        dark_mode,
        title: display_title,
        path: relative_path.clone(),
        loading: true,
        ..MobilePdfUiSnapshot::default()
    });
    let (bridge, mut cmd_rx) = MobilePdfBridge::new(initial);
    let slot = MobilePdfBridgeSlot(Arc::clone(&bridge));

    detach(async move {
        let mut state = (*bridge.latest_snapshot()).clone();
        let mut active_session: Option<PdfSessionId> = None;
        let mut cache: VecDeque<CachedPdfPageUri> = VecDeque::new();

        async fn open_and_render_first(
            backend: &Arc<dyn PdfBackend>,
            workspace_id: &WorkspaceId,
            relative_path: &str,
            state: &mut MobilePdfUiSnapshot,
            cache: &mut VecDeque<CachedPdfPageUri>,
        ) -> Result<PdfDocumentSnapshot, vibex_backend::BackendError> {
            let open_backend = Arc::clone(backend);
            let ws = workspace_id.clone();
            let path = relative_path.to_owned();
            let doc = crate::runtime::handle()
                .spawn(async move {
                    open_backend
                        .open_pdf_session(OpenPdfSessionRequest {
                            workspace_id: ws,
                            path,
                            password: None,
                        })
                        .await
                })
                .await
                .map_err(|err| {
                    vibex_backend::BackendError::failed("pdf_open_join_error", err.to_string())
                })??;

            state.page_count = doc.page_count;
            state.current_page = clamp_mobile_pdf_page(state.current_page, doc.page_count);
            if let Some(meta) = doc.pages.get(state.current_page) {
                state.page_width_pt = meta.width_points;
                state.page_height_pt = meta.height_points;
            }
            let width_px = target_width_for_zoom(state.zoom_percent);
            let (uri, w_pt, h_pt) = render_or_cached_page(
                backend,
                &doc.session_id,
                state.current_page,
                width_px,
                cache,
            )
            .await?;
            state.page_image_uri = Some(uri);
            state.page_width_pt = w_pt;
            state.page_height_pt = h_pt;
            Ok(doc)
        }

        match open_and_render_first(
            &pdf_backend,
            &workspace_id,
            &relative_path,
            &mut state,
            &mut cache,
        )
        .await
        {
            Ok(doc) => {
                if !alive.get() || file_read_run.get() != run_id {
                    let close_b = Arc::clone(&pdf_backend);
                    let sid = doc.session_id;
                    let _ = crate::runtime::handle()
                        .spawn(async move { close_b.close_pdf_session(sid).await })
                        .await;
                    return;
                }
                active_session = Some(doc.session_id.clone());
                state.loading = false;
                state.error = None;
                push_snapshot(&bridge, &mut state);

                // Opportunistic +1 page prefetch for snappy next-page navigation.
                if state.current_page + 1 < state.page_count {
                    let width_px = target_width_for_zoom(state.zoom_percent);
                    let _ = render_or_cached_page(
                        &pdf_backend,
                        &doc.session_id,
                        state.current_page + 1,
                        width_px,
                        &mut cache,
                    )
                    .await;
                }
            }
            Err(err) => {
                if !alive.get() || file_read_run.get() != run_id {
                    return;
                }
                state.loading = false;
                state.error = Some(format!("{}: {}", err.code, err.message));
                push_snapshot(&bridge, &mut state);
            }
        }

        while let Some(cmd) = cmd_rx.next().await {
            if !alive.get() || file_read_run.get() != run_id {
                break;
            }
            state.locale = NshLocale::from_shared(copy::language().locale());
            state.dark_mode = theme::background().l < 0.5;

            match cmd {
                MobilePdfCommand::QuotePage => {
                    on_quote_to_composer(format_pdf_page_quote(&state.path, state.current_page));
                }
                MobilePdfCommand::Retry => {
                    if let Some(old_sid) = active_session.take() {
                        let close_b = Arc::clone(&pdf_backend);
                        let _ = crate::runtime::handle()
                            .spawn(async move { close_b.close_pdf_session(old_sid).await })
                            .await;
                    }
                    cache.clear();
                    state.loading = true;
                    state.error = None;
                    push_snapshot(&bridge, &mut state);
                    match open_and_render_first(
                        &pdf_backend,
                        &workspace_id,
                        &relative_path,
                        &mut state,
                        &mut cache,
                    )
                    .await
                    {
                        Ok(doc) => {
                            active_session = Some(doc.session_id);
                            state.loading = false;
                            state.error = None;
                        }
                        Err(err) => {
                            state.loading = false;
                            state.error = Some(format!("{}: {}", err.code, err.message));
                        }
                    }
                    push_snapshot(&bridge, &mut state);
                }
                MobilePdfCommand::PrevPage
                | MobilePdfCommand::NextPage
                | MobilePdfCommand::GoToPage(_)
                | MobilePdfCommand::SetZoomPercent(_)
                | MobilePdfCommand::ResetZoom => {
                    let prev_page = state.current_page;
                    let prev_zoom = state.zoom_percent;
                    match cmd {
                        MobilePdfCommand::PrevPage => {
                            state.current_page = state.current_page.saturating_sub(1);
                        }
                        MobilePdfCommand::NextPage => {
                            state.current_page =
                                clamp_mobile_pdf_page(state.current_page + 1, state.page_count);
                        }
                        MobilePdfCommand::GoToPage(page) => {
                            state.current_page = clamp_mobile_pdf_page(page, state.page_count);
                        }
                        MobilePdfCommand::SetZoomPercent(z) => {
                            state.zoom_percent = clamp_mobile_pdf_zoom(z);
                        }
                        MobilePdfCommand::ResetZoom => {
                            state.zoom_percent = 100;
                        }
                        _ => {}
                    }
                    if state.current_page == prev_page && state.zoom_percent == prev_zoom {
                        continue;
                    }
                    let Some(sid) = active_session.clone() else {
                        continue;
                    };
                    let width_px = target_width_for_zoom(state.zoom_percent);
                    state.page_loading = true;
                    push_snapshot(&bridge, &mut state);

                    match render_or_cached_page(
                        &pdf_backend,
                        &sid,
                        state.current_page,
                        width_px,
                        &mut cache,
                    )
                    .await
                    {
                        Ok((uri, w_pt, h_pt)) => {
                            if !alive.get() || file_read_run.get() != run_id {
                                break;
                            }
                            state.page_image_uri = Some(uri);
                            state.page_width_pt = w_pt;
                            state.page_height_pt = h_pt;
                            state.page_loading = false;
                            state.error = None;
                            push_snapshot(&bridge, &mut state);

                            if state.current_page + 1 < state.page_count {
                                let _ = render_or_cached_page(
                                    &pdf_backend,
                                    &sid,
                                    state.current_page + 1,
                                    width_px,
                                    &mut cache,
                                )
                                .await;
                            }
                        }
                        Err(err) => {
                            state.page_loading = false;
                            state.error = Some(format!("{}: {}", err.code, err.message));
                            push_snapshot(&bridge, &mut state);
                        }
                    }
                }
            }
        }

        if let Some(sid) = active_session {
            let close_b = Arc::clone(&pdf_backend);
            let _ = crate::runtime::handle()
                .spawn(async move { close_b.close_pdf_session(sid).await })
                .await;
        }
    });

    slot
}
