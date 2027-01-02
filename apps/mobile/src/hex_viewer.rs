//! Native Mobile Hex Binary Inspector controller bridging `FileBackend`
//! (`WebRemoteBackend`) to [`vibex_inspect_ui::render_hex_workbench_with_bridge`]
//! (`compact_mode: true`).

use std::{cell::Cell, rc::Rc, sync::Arc};

use base64::Engine as _;
use futures_util::StreamExt as _;
use vibex_backend::FileBackend;
use vibex_core::{FILE_HEX_DEFAULT_PAGE_BYTES, FileHexSliceRequest, WorkspaceId};
use vibex_inspect_ui::{
    HexBridge, HexContentPhase, HexUiCommand, HexUiSnapshot, PtrEqArc, clamp_inspect_zoom,
    parse_hex_or_dec_offset,
};
use vibex_mobile_ui::{copy, screens::files::MobileHexBridgeSlot, theme};
use vibex_nsh_ui::NshLocale;

use crate::session::detach;

fn push_snapshot(bridge: &HexBridge, state: &mut HexUiSnapshot) {
    state.locale = NshLocale::from_shared(copy::language().locale());
    state.dark_mode = theme::background().l < 0.5;
    bridge.push_snapshot(Arc::new(state.clone()));
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn_mobile_hex_controller(
    file_backend: Arc<dyn FileBackend>,
    workspace_id: WorkspaceId,
    relative_path: String,
    display_title: String,
    run_id: u64,
    file_read_run: Rc<Cell<u64>>,
    alive: Rc<Cell<bool>>,
    on_quote_to_composer: Rc<dyn Fn(String)>,
) -> MobileHexBridgeSlot {
    let locale = NshLocale::from_shared(copy::language().locale());
    let dark_mode = theme::background().l < 0.5;
    let initial = Arc::new(HexUiSnapshot::loading(
        display_title,
        relative_path.clone(),
        dark_mode,
        None,
        locale,
        true,
        false,
    ));
    let (bridge, mut cmd_rx) = HexBridge::new(initial);
    let slot = MobileHexBridgeSlot(Arc::clone(&bridge));

    detach(async move {
        let mut state = (*bridge.latest_snapshot()).clone();

        async fn fetch_slice(
            backend: &Arc<dyn FileBackend>,
            workspace_id: &WorkspaceId,
            relative_path: &str,
            offset: u64,
            length: usize,
        ) -> Result<vibex_core::FileHexSliceResponse, vibex_backend::BackendError> {
            let b = Arc::clone(backend);
            let req = FileHexSliceRequest {
                workspace_id: workspace_id.clone(),
                path: relative_path.to_owned(),
                offset,
                length,
            };
            crate::runtime::handle()
                .spawn(async move { b.read_file_hex_slice(req).await })
                .await
                .map_err(|err| {
                    vibex_backend::BackendError::failed("mobile_hex_join_error", err.to_string())
                })?
        }

        let apply_slice =
            |state: &mut HexUiSnapshot,
             res: Result<vibex_core::FileHexSliceResponse, vibex_backend::BackendError>,
             select_rel: usize| {
                match res {
                    Ok(slice) => match base64::engine::general_purpose::STANDARD
                        .decode(&slice.bytes_base64)
                    {
                        Ok(bytes) => {
                            state.total_size = slice.total_size;
                            state.offset = slice.offset;
                            state.eof = slice.eof;
                            state.magic_label = slice.magic_label;
                            state.selected_rel = select_rel.min(bytes.len().saturating_sub(1));
                            state.bytes = PtrEqArc::new(bytes);
                            state.phase = HexContentPhase::Ready;
                        }
                        Err(err) => {
                            state.phase = HexContentPhase::Error(copy::fill(
                                "Failed to decode binary slice: {error}",
                                "解码二进制切片失败：{error}",
                                "解碼二進位切片失敗：{error}",
                                &[("error", err.to_string())],
                            ));
                        }
                    },
                    Err(err) => {
                        state.phase = HexContentPhase::Error(err.message);
                    }
                }
            };

        let first = fetch_slice(
            &file_backend,
            &workspace_id,
            &relative_path,
            0,
            FILE_HEX_DEFAULT_PAGE_BYTES,
        )
        .await;
        if !alive.get() || file_read_run.get() != run_id {
            return;
        }
        apply_slice(&mut state, first, 0);
        push_snapshot(&bridge, &mut state);

        while let Some(cmd) = cmd_rx.next().await {
            if !alive.get() || file_read_run.get() != run_id {
                break;
            }
            let page = state.page_size as u64;
            match cmd {
                HexUiCommand::FirstPage => {
                    state.phase = HexContentPhase::Loading;
                    push_snapshot(&bridge, &mut state);
                    let res = fetch_slice(
                        &file_backend,
                        &workspace_id,
                        &relative_path,
                        0,
                        state.page_size,
                    )
                    .await;
                    apply_slice(&mut state, res, 0);
                    push_snapshot(&bridge, &mut state);
                }
                HexUiCommand::PrevPage => {
                    let target = state.offset.saturating_sub(page);
                    state.phase = HexContentPhase::Loading;
                    push_snapshot(&bridge, &mut state);
                    let res = fetch_slice(
                        &file_backend,
                        &workspace_id,
                        &relative_path,
                        target,
                        state.page_size,
                    )
                    .await;
                    apply_slice(&mut state, res, 0);
                    push_snapshot(&bridge, &mut state);
                }
                HexUiCommand::NextPage => {
                    let next = state.offset.saturating_add(page);
                    if next < state.total_size {
                        state.phase = HexContentPhase::Loading;
                        push_snapshot(&bridge, &mut state);
                        let res = fetch_slice(
                            &file_backend,
                            &workspace_id,
                            &relative_path,
                            next,
                            state.page_size,
                        )
                        .await;
                        apply_slice(&mut state, res, 0);
                        push_snapshot(&bridge, &mut state);
                    }
                }
                HexUiCommand::LastPage => {
                    if state.total_size > 0 {
                        let target = (state.total_size.saturating_sub(1) / page) * page;
                        state.phase = HexContentPhase::Loading;
                        push_snapshot(&bridge, &mut state);
                        let res = fetch_slice(
                            &file_backend,
                            &workspace_id,
                            &relative_path,
                            target,
                            state.page_size,
                        )
                        .await;
                        apply_slice(&mut state, res, 0);
                        push_snapshot(&bridge, &mut state);
                    }
                }
                HexUiCommand::JumpToOffset(raw) => {
                    if let Some(target) = parse_hex_or_dec_offset(&raw) {
                        let clamped = target.min(state.total_size.saturating_sub(1));
                        let aligned = (clamped / page) * page;
                        let rel = usize::try_from(clamped.saturating_sub(aligned)).unwrap_or(0);
                        let res = fetch_slice(
                            &file_backend,
                            &workspace_id,
                            &relative_path,
                            aligned,
                            state.page_size,
                        )
                        .await;
                        apply_slice(&mut state, res, rel);
                        push_snapshot(&bridge, &mut state);
                    }
                }
                HexUiCommand::SelectByte(rel) => {
                    state.selected_rel = rel.min(state.bytes.len().saturating_sub(1));
                    push_snapshot(&bridge, &mut state);
                }
                HexUiCommand::StepByte(delta) => {
                    state.selected_rel = if delta < 0 {
                        state
                            .selected_rel
                            .saturating_sub(delta.unsigned_abs() as usize)
                    } else {
                        state
                            .selected_rel
                            .saturating_add(delta as usize)
                            .min(state.bytes.len().saturating_sub(1))
                    };
                    push_snapshot(&bridge, &mut state);
                }
                HexUiCommand::ToggleInspector => {
                    state.inspector_open = !state.inspector_open;
                    push_snapshot(&bridge, &mut state);
                }
                HexUiCommand::SetZoom(zoom) => {
                    state.zoom_percent = clamp_inspect_zoom(zoom);
                    push_snapshot(&bridge, &mut state);
                }
                HexUiCommand::ResetZoom => {
                    state.zoom_percent = 100;
                    push_snapshot(&bridge, &mut state);
                }
                HexUiCommand::QuoteSelection => {
                    on_quote_to_composer(state.active_anchor());
                }
                HexUiCommand::DismissNotice => {
                    state.notice = None;
                    push_snapshot(&bridge, &mut state);
                }
                HexUiCommand::Retry => {
                    state.phase = HexContentPhase::Loading;
                    push_snapshot(&bridge, &mut state);
                    let res = fetch_slice(
                        &file_backend,
                        &workspace_id,
                        &relative_path,
                        state.offset,
                        state.page_size,
                    )
                    .await;
                    let keep_sel = state.selected_rel;
                    apply_slice(&mut state, res, keep_sel);
                    push_snapshot(&bridge, &mut state);
                }
                HexUiCommand::OpenInSystemApp => {}
            }
        }
    });

    slot
}
