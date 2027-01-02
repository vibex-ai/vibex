//! Native Mobile Large Log Stream controller bridging `FileBackend`
//! (`WebRemoteBackend`) to [`vibex_inspect_ui::render_log_stream_workbench_with_bridge`]
//! (`compact_mode: true`).

use std::{cell::Cell, rc::Rc, sync::Arc};

use futures_util::StreamExt as _;
use vibex_backend::FileBackend;
use vibex_core::{FILE_LINES_WINDOW_DEFAULT_LINES, FileLinesWindowRequest, WorkspaceId};
use vibex_inspect_ui::{
    LogStreamBridge, LogStreamContentPhase, LogStreamUiCommand, LogStreamUiSnapshot, PtrEqArc,
    clamp_inspect_zoom,
};
use vibex_mobile_ui::{copy, screens::files::MobileLogStreamBridgeSlot, theme};
use vibex_nsh_ui::NshLocale;

use crate::session::detach;

fn push_snapshot(bridge: &LogStreamBridge, state: &mut LogStreamUiSnapshot) {
    state.locale = NshLocale::from_shared(copy::language().locale());
    state.dark_mode = theme::background().l < 0.5;
    bridge.push_snapshot(Arc::new(state.clone()));
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn_mobile_log_stream_controller(
    file_backend: Arc<dyn FileBackend>,
    workspace_id: WorkspaceId,
    relative_path: String,
    display_title: String,
    initial_line: Option<u32>,
    run_id: u64,
    file_read_run: Rc<Cell<u64>>,
    alive: Rc<Cell<bool>>,
    on_quote_to_composer: Rc<dyn Fn(String)>,
) -> MobileLogStreamBridgeSlot {
    let locale = NshLocale::from_shared(copy::language().locale());
    let dark_mode = theme::background().l < 0.5;
    let initial = Arc::new(LogStreamUiSnapshot::loading(
        display_title,
        relative_path.clone(),
        dark_mode,
        None,
        locale,
        true,
        false,
    ));
    let (bridge, mut cmd_rx) = LogStreamBridge::new(initial);
    let slot = MobileLogStreamBridgeSlot(Arc::clone(&bridge));

    detach(async move {
        let mut state = (*bridge.latest_snapshot()).clone();

        async fn fetch_window(
            backend: &Arc<dyn FileBackend>,
            workspace_id: &WorkspaceId,
            relative_path: &str,
            start_line: u64,
            from_tail: bool,
            filter_query: &str,
        ) -> Result<vibex_core::FileLinesWindowResponse, vibex_backend::BackendError> {
            let b = Arc::clone(backend);
            let req = FileLinesWindowRequest {
                workspace_id: workspace_id.clone(),
                path: relative_path.to_owned(),
                start_line: start_line.max(1),
                line_count: FILE_LINES_WINDOW_DEFAULT_LINES,
                from_tail,
                filter_query: (!filter_query.trim().is_empty())
                    .then(|| filter_query.trim().to_owned()),
                encoding_override: None,
            };
            crate::runtime::handle()
                .spawn(async move { b.read_file_lines_window(req).await })
                .await
                .map_err(|err| {
                    vibex_backend::BackendError::failed(
                        "mobile_log_stream_join_error",
                        err.to_string(),
                    )
                })?
        }

        let apply_window = |state: &mut LogStreamUiSnapshot,
                            res: Result<
            vibex_core::FileLinesWindowResponse,
            vibex_backend::BackendError,
        >| match res {
            Ok(win) => {
                state.file_size_bytes = win.file_size_bytes;
                state.encoding = win.encoding;
                state.start_line = win.start_line;
                state.end_line = win.end_line;
                state.estimated_total_lines = win.estimated_total_lines;
                state.has_more = win.has_more;
                state.from_tail = win.from_tail;
                state.filter_active = win.filter_active;
                state.lines = PtrEqArc::new(win.lines);
                state.selected_start_line = None;
                state.selected_end_line = None;
                state.phase = LogStreamContentPhase::Ready;
            }
            Err(err) => {
                state.phase = LogStreamContentPhase::Error(err.message);
            }
        };

        let start = u64::from(initial_line.unwrap_or(1)).max(1);
        let first = fetch_window(
            &file_backend,
            &workspace_id,
            &relative_path,
            start,
            false,
            "",
        )
        .await;
        if !alive.get() || file_read_run.get() != run_id {
            return;
        }
        apply_window(&mut state, first);
        push_snapshot(&bridge, &mut state);

        let step = FILE_LINES_WINDOW_DEFAULT_LINES as u64;
        while let Some(cmd) = cmd_rx.next().await {
            if !alive.get() || file_read_run.get() != run_id {
                break;
            }
            match cmd {
                LogStreamUiCommand::JumpHead => {
                    state.phase = LogStreamContentPhase::Loading;
                    push_snapshot(&bridge, &mut state);
                    let res = fetch_window(
                        &file_backend,
                        &workspace_id,
                        &relative_path,
                        1,
                        false,
                        &state.filter_query,
                    )
                    .await;
                    apply_window(&mut state, res);
                    push_snapshot(&bridge, &mut state);
                }
                LogStreamUiCommand::JumpTail => {
                    state.filter_query.clear();
                    state.phase = LogStreamContentPhase::Loading;
                    push_snapshot(&bridge, &mut state);
                    let res =
                        fetch_window(&file_backend, &workspace_id, &relative_path, 1, true, "")
                            .await;
                    apply_window(&mut state, res);
                    push_snapshot(&bridge, &mut state);
                }
                LogStreamUiCommand::PrevWindow => {
                    let target = state.start_line.saturating_sub(step).max(1);
                    state.phase = LogStreamContentPhase::Loading;
                    push_snapshot(&bridge, &mut state);
                    let res = fetch_window(
                        &file_backend,
                        &workspace_id,
                        &relative_path,
                        target,
                        false,
                        &state.filter_query,
                    )
                    .await;
                    apply_window(&mut state, res);
                    push_snapshot(&bridge, &mut state);
                }
                LogStreamUiCommand::NextWindow => {
                    if state.has_more {
                        let target = state.end_line.saturating_add(1);
                        state.phase = LogStreamContentPhase::Loading;
                        push_snapshot(&bridge, &mut state);
                        let res = fetch_window(
                            &file_backend,
                            &workspace_id,
                            &relative_path,
                            target,
                            false,
                            &state.filter_query,
                        )
                        .await;
                        apply_window(&mut state, res);
                        push_snapshot(&bridge, &mut state);
                    }
                }
                LogStreamUiCommand::JumpToLine(line) => {
                    state.phase = LogStreamContentPhase::Loading;
                    push_snapshot(&bridge, &mut state);
                    let res = fetch_window(
                        &file_backend,
                        &workspace_id,
                        &relative_path,
                        line.max(1),
                        false,
                        &state.filter_query,
                    )
                    .await;
                    apply_window(&mut state, res);
                    push_snapshot(&bridge, &mut state);
                }
                LogStreamUiCommand::ApplyFilter(query) => {
                    state.filter_query = query.trim().to_string();
                    state.phase = LogStreamContentPhase::Loading;
                    push_snapshot(&bridge, &mut state);
                    let res = fetch_window(
                        &file_backend,
                        &workspace_id,
                        &relative_path,
                        1,
                        false,
                        &state.filter_query,
                    )
                    .await;
                    apply_window(&mut state, res);
                    push_snapshot(&bridge, &mut state);
                }
                LogStreamUiCommand::ClearFilter => {
                    state.filter_query.clear();
                    state.phase = LogStreamContentPhase::Loading;
                    push_snapshot(&bridge, &mut state);
                    let res = fetch_window(
                        &file_backend,
                        &workspace_id,
                        &relative_path,
                        state.start_line.max(1),
                        false,
                        "",
                    )
                    .await;
                    apply_window(&mut state, res);
                    push_snapshot(&bridge, &mut state);
                }
                LogStreamUiCommand::SelectLine(line_no) => {
                    match (state.selected_start_line, state.selected_end_line) {
                        (Some(s), Some(e)) if s == e && s != line_no => {
                            state.selected_start_line = Some(s.min(line_no));
                            state.selected_end_line = Some(s.max(line_no));
                        }
                        _ => {
                            state.selected_start_line = Some(line_no);
                            state.selected_end_line = Some(line_no);
                        }
                    }
                    push_snapshot(&bridge, &mut state);
                }
                LogStreamUiCommand::Refresh | LogStreamUiCommand::Retry => {
                    state.phase = LogStreamContentPhase::Loading;
                    push_snapshot(&bridge, &mut state);
                    let res = fetch_window(
                        &file_backend,
                        &workspace_id,
                        &relative_path,
                        state.start_line.max(1),
                        state.from_tail,
                        &state.filter_query,
                    )
                    .await;
                    apply_window(&mut state, res);
                    push_snapshot(&bridge, &mut state);
                }
                LogStreamUiCommand::SetZoom(zoom) => {
                    state.zoom_percent = clamp_inspect_zoom(zoom);
                    push_snapshot(&bridge, &mut state);
                }
                LogStreamUiCommand::ResetZoom => {
                    state.zoom_percent = 100;
                    push_snapshot(&bridge, &mut state);
                }
                LogStreamUiCommand::QuoteSelection => {
                    on_quote_to_composer(state.active_anchor());
                }
                LogStreamUiCommand::DismissNotice => {
                    state.notice = None;
                    push_snapshot(&bridge, &mut state);
                }
                LogStreamUiCommand::OpenInSystemApp => {}
            }
        }
    });

    slot
}
