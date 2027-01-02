//! Native Mobile Archive controller bridging `ArchiveBackend` (`WebRemoteBackend`)
//! to [`vibex_archive_ui::render_archive_workbench_with_bridge`] (`compact_mode: true`).

use std::{cell::Cell, rc::Rc, sync::Arc};

use futures_util::StreamExt as _;
use vibex_archive_ui::{
    ArchiveBridge, ArchiveContentPhase, ArchiveUiCommand, ArchiveUiSnapshot, PtrEqArc,
    clamp_archive_zoom, format_human_bytes,
};
use vibex_backend::ArchiveBackend;
use vibex_core::{
    ArchiveEntryKind, ArchiveSessionId, ExtractArchiveRequest, OpenArchiveSessionRequest,
    ReadArchiveEntryRequest, WorkspaceId,
};
use vibex_mobile_ui::{copy, screens::files::MobileArchiveBridgeSlot, theme};
use vibex_nsh_ui::NshLocale;

use crate::session::detach;

fn push_snapshot(bridge: &ArchiveBridge, state: &mut ArchiveUiSnapshot) {
    state.locale = NshLocale::from_shared(copy::language().locale());
    state.dark_mode = theme::background().l < 0.5;
    state.revision = state.revision.saturating_add(1);
    bridge.push_snapshot(Arc::new(state.clone()));
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn_mobile_archive_controller(
    archive_backend: Arc<dyn ArchiveBackend>,
    workspace_id: WorkspaceId,
    relative_path: String,
    display_title: String,
    run_id: u64,
    file_read_run: Rc<Cell<u64>>,
    alive: Rc<Cell<bool>>,
    on_quote_to_composer: Rc<dyn Fn(String)>,
) -> MobileArchiveBridgeSlot {
    let locale = NshLocale::from_shared(copy::language().locale());
    let dark_mode = theme::background().l < 0.5;

    let initial = Arc::new(ArchiveUiSnapshot {
        revision: 1,
        locale,
        dark_mode,
        compact_mode: true,
        sidebar_open: false,
        phase: ArchiveContentPhase::Loading,
        display_title,
        relative_path: Some(relative_path.clone()),
        system_open_available: false,
        busy: true,
        ..ArchiveUiSnapshot::default()
    });
    let (bridge, mut cmd_rx) = ArchiveBridge::new(initial);
    let slot = MobileArchiveBridgeSlot(Arc::clone(&bridge));

    detach(async move {
        let mut state = (*bridge.latest_snapshot()).clone();
        let mut active_session: Option<ArchiveSessionId> = None;

        async fn open_archive(
            backend: &Arc<dyn ArchiveBackend>,
            workspace_id: &WorkspaceId,
            relative_path: &str,
        ) -> Result<vibex_core::ArchiveDocumentSnapshot, vibex_backend::BackendError> {
            let b = Arc::clone(backend);
            let ws = workspace_id.clone();
            let path = relative_path.to_owned();
            crate::runtime::handle()
                .spawn(async move {
                    b.open_archive_session(OpenArchiveSessionRequest {
                        workspace_id: Some(ws),
                        path,
                    })
                    .await
                })
                .await
                .map_err(|err| {
                    vibex_backend::BackendError::failed(
                        "mobile_archive_join_error",
                        err.to_string(),
                    )
                })?
        }

        async fn load_entry(
            backend: &Arc<dyn ArchiveBackend>,
            session_id: ArchiveSessionId,
            entry_path: String,
        ) -> Result<vibex_core::ArchiveEntryPreview, vibex_backend::BackendError> {
            let b = Arc::clone(backend);
            crate::runtime::handle()
                .spawn(async move {
                    b.read_archive_entry(ReadArchiveEntryRequest {
                        session_id,
                        entry_path,
                        max_bytes: None,
                    })
                    .await
                })
                .await
                .map_err(|err| {
                    vibex_backend::BackendError::failed(
                        "mobile_archive_join_error",
                        err.to_string(),
                    )
                })?
        }

        match open_archive(&archive_backend, &workspace_id, &relative_path).await {
            Ok(doc) => {
                if !alive.get() || file_read_run.get() != run_id {
                    let close_b = Arc::clone(&archive_backend);
                    let sid = doc.session_id;
                    let _ = crate::runtime::handle()
                        .spawn(async move { close_b.close_archive_session(sid).await })
                        .await;
                    return;
                }
                let first_file = doc
                    .entries
                    .iter()
                    .find(|e| e.kind == ArchiveEntryKind::File && !e.is_encrypted)
                    .map(|e| e.path.clone());
                active_session = Some(doc.session_id.clone());
                state.display_title = doc.title.clone();
                state.document = Some(PtrEqArc::new(doc));
                state.phase = ArchiveContentPhase::Ready;
                state.busy = false;
                push_snapshot(&bridge, &mut state);

                if let (Some(sid), Some(entry)) = (active_session.clone(), first_file) {
                    state.selected_entry_path = Some(entry.clone());
                    state.entry_loading = true;
                    push_snapshot(&bridge, &mut state);
                    match load_entry(&archive_backend, sid, entry).await {
                        Ok(preview) => {
                            state.entry_preview = Some(PtrEqArc::new(preview));
                            state.entry_error = None;
                        }
                        Err(err) => {
                            state.entry_preview = None;
                            state.entry_error = Some(err.message);
                        }
                    }
                    state.entry_loading = false;
                    push_snapshot(&bridge, &mut state);
                }
            }
            Err(err) => {
                if !alive.get() || file_read_run.get() != run_id {
                    return;
                }
                state.phase = ArchiveContentPhase::Error {
                    code: err.code,
                    message: err.message,
                };
                state.busy = false;
                push_snapshot(&bridge, &mut state);
            }
        }

        while let Some(cmd) = cmd_rx.next().await {
            if !alive.get() || file_read_run.get() != run_id {
                break;
            }
            match cmd {
                ArchiveUiCommand::ToggleSidebar => {
                    state.sidebar_open = !state.sidebar_open;
                    push_snapshot(&bridge, &mut state);
                }
                ArchiveUiCommand::SetFilter(query) => {
                    state.filter_query = query;
                    push_snapshot(&bridge, &mut state);
                }
                ArchiveUiCommand::SelectEntry(path) => {
                    let Some(sid) = active_session.clone() else {
                        continue;
                    };
                    state.sidebar_open = false;
                    state.selected_entry_path = Some(path.clone());
                    state.entry_loading = true;
                    state.entry_error = None;
                    push_snapshot(&bridge, &mut state);
                    match load_entry(&archive_backend, sid, path).await {
                        Ok(preview) => {
                            state.entry_preview = Some(PtrEqArc::new(preview));
                            state.entry_error = None;
                        }
                        Err(err) => {
                            state.entry_preview = None;
                            state.entry_error = Some(err.message);
                        }
                    }
                    state.entry_loading = false;
                    push_snapshot(&bridge, &mut state);
                }
                ArchiveUiCommand::ExtractAll | ArchiveUiCommand::ExtractSelected => {
                    let Some(sid) = active_session.clone() else {
                        continue;
                    };
                    let entry_paths = if matches!(cmd, ArchiveUiCommand::ExtractSelected) {
                        state.selected_entry_path.clone().into_iter().collect()
                    } else {
                        Vec::new()
                    };
                    state.extracting = true;
                    state.notice = None;
                    push_snapshot(&bridge, &mut state);
                    let b = Arc::clone(&archive_backend);
                    let res = crate::runtime::handle()
                        .spawn(async move {
                            b.extract_archive(ExtractArchiveRequest {
                                session_id: sid,
                                target_subdir: None,
                                entry_paths,
                            })
                            .await
                        })
                        .await;
                    state.extracting = false;
                    match res {
                        Ok(Ok(out)) => {
                            state.notice = Some(copy::fill(
                                "Extracted {files} files ({size}) to {dir}",
                                "已解压 {files} 个文件（{size}）到 {dir}",
                                "已解壓 {files} 個檔案（{size}）至 {dir}",
                                &[
                                    ("files", out.extracted_files.to_string()),
                                    ("size", format_human_bytes(out.extracted_bytes)),
                                    ("dir", out.destination_dir),
                                ],
                            ));
                        }
                        Ok(Err(err)) => {
                            state.notice = Some(err.message);
                        }
                        Err(err) => {
                            state.notice = Some(err.to_string());
                        }
                    }
                    push_snapshot(&bridge, &mut state);
                }
                ArchiveUiCommand::QuoteSelection => {
                    if let Some(anchor) = state.format_quote_anchor() {
                        on_quote_to_composer(anchor);
                    }
                }
                ArchiveUiCommand::SetZoom(zoom) => {
                    state.zoom_percent = clamp_archive_zoom(zoom);
                    push_snapshot(&bridge, &mut state);
                }
                ArchiveUiCommand::DismissNotice => {
                    state.notice = None;
                    push_snapshot(&bridge, &mut state);
                }
                ArchiveUiCommand::Reload => {
                    state.phase = ArchiveContentPhase::Loading;
                    state.busy = true;
                    push_snapshot(&bridge, &mut state);
                    match open_archive(&archive_backend, &workspace_id, &relative_path).await {
                        Ok(doc) => {
                            if let Some(prev) = active_session.replace(doc.session_id.clone()) {
                                let close_b = Arc::clone(&archive_backend);
                                let _ = crate::runtime::handle()
                                    .spawn(async move { close_b.close_archive_session(prev).await })
                                    .await;
                            }
                            state.document = Some(PtrEqArc::new(doc));
                            state.phase = ArchiveContentPhase::Ready;
                            state.busy = false;
                        }
                        Err(err) => {
                            state.phase = ArchiveContentPhase::Error {
                                code: err.code,
                                message: err.message,
                            };
                            state.busy = false;
                        }
                    }
                    push_snapshot(&bridge, &mut state);
                }
                ArchiveUiCommand::OpenInSystemApp => {}
            }
        }

        if let Some(sid) = active_session {
            let close_b = Arc::clone(&archive_backend);
            let _ = crate::runtime::handle()
                .spawn(async move { close_b.close_archive_session(sid).await })
                .await;
        }
    });

    slot
}
