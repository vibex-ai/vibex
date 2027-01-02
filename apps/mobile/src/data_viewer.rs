//! Native Mobile Structured Data controller bridging `DataBackend` (`WebRemoteBackend`)
//! to [`vibex_data_ui::render_data_workbench_with_bridge`] (`compact_mode: true`).
//!
//! Enables compact mobile browsing of CSV/TSV, read-only SQLite (tables/views +
//! bounded SQL queries), and Parquet over Remote Protocol v2, with `@path#...`
//! conversation grounding.

use std::{cell::Cell, rc::Rc, sync::Arc};

use futures_util::StreamExt as _;
use vibex_backend::DataBackend;
use vibex_core::{
    DEFAULT_DATA_VIEWPORT_COLS, DEFAULT_DATA_VIEWPORT_ROWS, DataCellEdit, DataSessionId,
    DataSortDirection, DataSortSpec, DataSourceFormat, ExecuteDataSqlRequest,
    OpenDataSessionRequest, ReadDataViewportRequest, SaveDataDocumentRequest,
    UpdateDataCellsRequest, WorkspaceId,
};
use vibex_data_ui::{
    DataActiveCell, DataBridge, DataContentPhase, DataUiCommand, DataUiSnapshot, PtrEqArc,
    clamp_data_zoom, compute_viewport_selection_stats,
};
use vibex_mobile_ui::{copy, screens::files::MobileDataBridgeSlot, theme};
use vibex_nsh_ui::NshLocale;

use crate::session::detach;

fn push_snapshot(bridge: &DataBridge, state: &mut DataUiSnapshot) {
    state.locale = NshLocale::from_shared(copy::language().locale());
    state.dark_mode = theme::background().l < 0.5;
    state.revision = state.revision.saturating_add(1);
    bridge.push_snapshot(Arc::new(state.clone()));
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn_mobile_data_controller(
    data_backend: Arc<dyn DataBackend>,
    workspace_id: WorkspaceId,
    relative_path: String,
    display_title: String,
    run_id: u64,
    file_read_run: Rc<Cell<u64>>,
    alive: Rc<Cell<bool>>,
    on_quote_to_composer: Rc<dyn Fn(String)>,
) -> MobileDataBridgeSlot {
    let locale = NshLocale::from_shared(copy::language().locale());
    let dark_mode = theme::background().l < 0.5;

    let initial = Arc::new(DataUiSnapshot {
        revision: 1,
        locale,
        dark_mode,
        compact_mode: true,
        phase: DataContentPhase::Loading,
        display_title,
        relative_path: Some(relative_path.clone()),
        system_open_available: false,
        busy: true,
        ..DataUiSnapshot::default()
    });
    let (bridge, mut cmd_rx) = DataBridge::new(initial);
    let slot = MobileDataBridgeSlot(Arc::clone(&bridge));

    detach(async move {
        let mut state = (*bridge.latest_snapshot()).clone();
        let mut active_session: Option<DataSessionId> = None;
        let mut row_start: u64 = 0;
        let mut delimiter_override: Option<char> = None;
        let mut has_header_override: Option<bool> = None;

        async fn open_and_hydrate(
            backend: &Arc<dyn DataBackend>,
            workspace_id: &WorkspaceId,
            relative_path: &str,
            delimiter_override: Option<char>,
            has_header_override: Option<bool>,
        ) -> Result<
            (vibex_core::DataDocumentSnapshot, vibex_core::DataViewport),
            vibex_backend::BackendError,
        > {
            let b = Arc::clone(backend);
            let ws = workspace_id.clone();
            let path = relative_path.to_owned();
            crate::runtime::handle()
                .spawn(async move {
                    let doc = b
                        .open_data_session(OpenDataSessionRequest {
                            workspace_id: Some(ws),
                            path,
                            delimiter_override,
                            has_header: has_header_override,
                            encoding_override: None,
                        })
                        .await?;
                    let vp = b
                        .read_data_viewport(ReadDataViewportRequest {
                            session_id: doc.session_id.clone(),
                            relation: (!doc.active_relation.is_empty())
                                .then(|| doc.active_relation.clone()),
                            row_start: 0,
                            row_count: DEFAULT_DATA_VIEWPORT_ROWS,
                            col_start: 0,
                            col_count: DEFAULT_DATA_VIEWPORT_COLS,
                            sort: None,
                            filter: None,
                        })
                        .await?;
                    Ok((doc, vp))
                })
                .await
                .map_err(|err| {
                    vibex_backend::BackendError::failed("mobile_data_join_error", err.to_string())
                })?
        }

        match open_and_hydrate(
            &data_backend,
            &workspace_id,
            &relative_path,
            delimiter_override,
            has_header_override,
        )
        .await
        {
            Ok((doc, vp)) => {
                if !alive.get() || file_read_run.get() != run_id {
                    let close_b = Arc::clone(&data_backend);
                    let sid = doc.session_id;
                    let _ = crate::runtime::handle()
                        .spawn(async move { close_b.close_data_session(sid).await })
                        .await;
                    return;
                }
                active_session = Some(doc.session_id.clone());
                if doc.format == DataSourceFormat::Sqlite
                    && state.sql_query.is_empty()
                    && !doc.active_relation.is_empty()
                {
                    state.sql_query = format!(
                        "SELECT * FROM \"{}\" LIMIT 100",
                        doc.active_relation.replace('"', "\"\"")
                    );
                }
                state.document = Some(PtrEqArc::new(doc));
                state.viewport = Some(PtrEqArc::new(vp));
                state.phase = DataContentPhase::Ready;
                state.busy = false;
                push_snapshot(&bridge, &mut state);
            }
            Err(err) => {
                if !alive.get() || file_read_run.get() != run_id {
                    return;
                }
                state.phase = DataContentPhase::Error {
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
            state.locale = NshLocale::from_shared(copy::language().locale());
            state.dark_mode = theme::background().l < 0.5;

            match cmd {
                DataUiCommand::SetMode(mode) => {
                    state.mode = mode;
                    push_snapshot(&bridge, &mut state);
                }
                DataUiCommand::SwitchToSource => {}
                DataUiCommand::ToggleSidebar => {
                    state.sidebar_open = !state.sidebar_open;
                    push_snapshot(&bridge, &mut state);
                }
                DataUiCommand::QuoteSelectionToChat => {
                    if let Some(anchor) = state.format_quote_anchor() {
                        on_quote_to_composer(anchor);
                    }
                }
                DataUiCommand::SetZoomPercent(z) => {
                    state.zoom_percent = clamp_data_zoom(z);
                    push_snapshot(&bridge, &mut state);
                }
                DataUiCommand::ResetZoom => {
                    state.zoom_percent = 100;
                    push_snapshot(&bridge, &mut state);
                }
                DataUiCommand::DismissNotice => {
                    state.notice = None;
                    push_snapshot(&bridge, &mut state);
                }
                DataUiCommand::OpenInSystemApp | DataUiCommand::ExportCsv { .. } => {
                    state.notice = Some(
                        copy::text(
                            "CSV export is available on Desktop",
                            "请在桌面端使用导出 CSV",
                            "請在桌面端使用匯出 CSV",
                        )
                        .to_owned(),
                    );
                    push_snapshot(&bridge, &mut state);
                }
                DataUiCommand::RetryLoad
                | DataUiCommand::SetDelimiter(_)
                | DataUiCommand::ToggleHasHeader => {
                    if let DataUiCommand::SetDelimiter(d) = cmd {
                        delimiter_override = Some(d);
                    } else if matches!(cmd, DataUiCommand::ToggleHasHeader) {
                        let cur = state.document.as_ref().is_none_or(|d| d.has_header);
                        has_header_override = Some(!cur);
                    }
                    if let Some(old_sid) = active_session.take() {
                        let close_b = Arc::clone(&data_backend);
                        let _ = crate::runtime::handle()
                            .spawn(async move { close_b.close_data_session(old_sid).await })
                            .await;
                    }
                    row_start = 0;
                    state.phase = DataContentPhase::Loading;
                    state.busy = true;
                    push_snapshot(&bridge, &mut state);
                    match open_and_hydrate(
                        &data_backend,
                        &workspace_id,
                        &relative_path,
                        delimiter_override,
                        has_header_override,
                    )
                    .await
                    {
                        Ok((doc, vp)) => {
                            active_session = Some(doc.session_id.clone());
                            state.document = Some(PtrEqArc::new(doc));
                            state.viewport = Some(PtrEqArc::new(vp));
                            state.phase = DataContentPhase::Ready;
                        }
                        Err(err) => {
                            state.phase = DataContentPhase::Error {
                                code: err.code,
                                message: err.message,
                            };
                        }
                    }
                    state.busy = false;
                    push_snapshot(&bridge, &mut state);
                }
                DataUiCommand::SelectCell { row, col } => {
                    if let Some(vp) = state.viewport.as_ref() {
                        let lr = row.saturating_sub(vp.row_start) as usize;
                        let lc = col.saturating_sub(vp.col_start);
                        let col_name = vp
                            .columns
                            .get(lc)
                            .map(|c| c.name.clone())
                            .unwrap_or_else(|| format!("col_{col}"));
                        let cell = vp.rows.get(lr).and_then(|r| r.get(lc));
                        state.selected_cell = Some(DataActiveCell {
                            row,
                            col,
                            col_name,
                            raw_value: cell
                                .map(|c| {
                                    if c.is_null {
                                        String::new()
                                    } else {
                                        c.display.clone()
                                    }
                                })
                                .unwrap_or_default(),
                            is_null: cell.is_some_and(|c| c.is_null),
                        });
                        state.selection_range = Some((row, col, row, col));
                        state.selection_stats =
                            compute_viewport_selection_stats(vp, row, col, row, col);
                        push_snapshot(&bridge, &mut state);
                    }
                }
                DataUiCommand::SelectRange { r1, c1, r2, c2 } => {
                    if let Some(vp) = state.viewport.as_ref() {
                        state.selection_range = Some((r1, c1, r2, c2));
                        state.selection_stats =
                            compute_viewport_selection_stats(vp, r1, c1, r2, c2);
                        push_snapshot(&bridge, &mut state);
                    }
                }
                DataUiCommand::UpdateCellValue { row, col, value } => {
                    let Some(sid) = active_session.clone() else {
                        continue;
                    };
                    let b = Arc::clone(&data_backend);
                    let sort = state.sort;
                    let filter =
                        (!state.filter_query.trim().is_empty()).then(|| state.filter_query.clone());
                    let res = crate::runtime::handle()
                        .spawn(async move {
                            let doc = b
                                .update_data_cells(UpdateDataCellsRequest {
                                    session_id: sid.clone(),
                                    edits: vec![DataCellEdit { row, col, value }],
                                })
                                .await?;
                            let vp = b
                                .read_data_viewport(ReadDataViewportRequest {
                                    session_id: sid,
                                    relation: None,
                                    row_start,
                                    row_count: DEFAULT_DATA_VIEWPORT_ROWS,
                                    col_start: 0,
                                    col_count: DEFAULT_DATA_VIEWPORT_COLS,
                                    sort,
                                    filter,
                                })
                                .await?;
                            Ok::<_, vibex_backend::BackendError>((doc, vp))
                        })
                        .await;
                    if let Ok(Ok((doc, vp))) = res {
                        state.document = Some(PtrEqArc::new(doc));
                        state.viewport = Some(PtrEqArc::new(vp));
                        push_snapshot(&bridge, &mut state);
                    }
                }
                DataUiCommand::Save => {
                    let Some(sid) = active_session.clone() else {
                        continue;
                    };
                    let b = Arc::clone(&data_backend);
                    let res = crate::runtime::handle()
                        .spawn(async move {
                            b.save_data_document(SaveDataDocumentRequest { session_id: sid })
                                .await
                        })
                        .await;
                    match res {
                        Ok(Ok(doc)) => {
                            state.document = Some(PtrEqArc::new(doc));
                            state.notice = Some(copy::text("Saved", "已保存", "已儲存").to_owned());
                        }
                        Ok(Err(err)) => {
                            state.notice = Some(format!("{}: {}", err.code, err.message));
                        }
                        Err(err) => {
                            state.notice = Some(err.to_string());
                        }
                    }
                    push_snapshot(&bridge, &mut state);
                }
                DataUiCommand::ExecuteSql(sql) => {
                    let Some(sid) = active_session.clone() else {
                        continue;
                    };
                    state.sql_query = sql.clone();
                    state.sql_error = None;
                    state.sql_running = true;
                    push_snapshot(&bridge, &mut state);

                    let b = Arc::clone(&data_backend);
                    let res = crate::runtime::handle()
                        .spawn(async move {
                            b.execute_data_sql(ExecuteDataSqlRequest {
                                session_id: sid,
                                sql,
                                limit: None,
                            })
                            .await
                        })
                        .await;
                    state.sql_running = false;
                    match res {
                        Ok(Ok(out)) => {
                            state.sql_result = Some(PtrEqArc::new(out));
                            state.sql_error = None;
                        }
                        Ok(Err(err)) => {
                            state.sql_error = Some(err.message);
                        }
                        Err(err) => {
                            state.sql_error = Some(err.to_string());
                        }
                    }
                    push_snapshot(&bridge, &mut state);
                }
                DataUiCommand::SelectRelation(_)
                | DataUiCommand::StepPage { .. }
                | DataUiCommand::ApplyFilter(_)
                | DataUiCommand::ToggleSortColumn(_)
                | DataUiCommand::ClearSort => {
                    let Some(sid) = active_session.clone() else {
                        continue;
                    };
                    let mut relation_override = None;
                    match cmd {
                        DataUiCommand::SelectRelation(rel) => {
                            relation_override = Some(rel);
                            row_start = 0;
                            state.sort = None;
                            state.filter_query.clear();
                            state.sidebar_open = false;
                        }
                        DataUiCommand::StepPage { forward } => {
                            let step = DEFAULT_DATA_VIEWPORT_ROWS as u64;
                            let total = state
                                .viewport
                                .as_ref()
                                .map(|v| v.filtered_total_rows)
                                .unwrap_or(0);
                            if forward {
                                let next = row_start.saturating_add(step);
                                if next < total {
                                    row_start = next;
                                }
                            } else {
                                row_start = row_start.saturating_sub(step);
                            }
                        }
                        DataUiCommand::ApplyFilter(q) => {
                            state.filter_query = q;
                            row_start = 0;
                        }
                        DataUiCommand::ToggleSortColumn(col_index) => {
                            state.sort = match state.sort {
                                Some(s)
                                    if s.column_index == col_index
                                        && s.direction == DataSortDirection::Asc =>
                                {
                                    Some(DataSortSpec {
                                        column_index: col_index,
                                        direction: DataSortDirection::Desc,
                                    })
                                }
                                Some(s)
                                    if s.column_index == col_index
                                        && s.direction == DataSortDirection::Desc =>
                                {
                                    None
                                }
                                _ => Some(DataSortSpec {
                                    column_index: col_index,
                                    direction: DataSortDirection::Asc,
                                }),
                            };
                            row_start = 0;
                        }
                        DataUiCommand::ClearSort => {
                            state.sort = None;
                            row_start = 0;
                        }
                        _ => {}
                    }

                    let rel = relation_override.or_else(|| {
                        state
                            .document
                            .as_ref()
                            .map(|d| d.active_relation.clone())
                            .filter(|r| !r.is_empty())
                    });
                    let sort = state.sort;
                    let filter =
                        (!state.filter_query.trim().is_empty()).then(|| state.filter_query.clone());
                    let b = Arc::clone(&data_backend);
                    state.busy = true;
                    push_snapshot(&bridge, &mut state);

                    let res = crate::runtime::handle()
                        .spawn(async move {
                            b.read_data_viewport(ReadDataViewportRequest {
                                session_id: sid,
                                relation: rel,
                                row_start,
                                row_count: DEFAULT_DATA_VIEWPORT_ROWS,
                                col_start: 0,
                                col_count: DEFAULT_DATA_VIEWPORT_COLS,
                                sort,
                                filter,
                            })
                            .await
                        })
                        .await;
                    state.busy = false;
                    if let Ok(Ok(vp)) = res {
                        if let Some(doc_arc) = state.document.as_ref()
                            && !vp.relation.is_empty()
                            && doc_arc.active_relation != vp.relation
                        {
                            let mut updated = (**doc_arc).clone();
                            updated.active_relation = vp.relation.clone();
                            updated.columns = vp.columns.clone();
                            updated.total_rows = vp.total_rows;
                            if let Some(rm) =
                                updated.relations.iter().find(|r| r.name == vp.relation)
                            {
                                updated.schema_ddl = rm.sql_definition.clone();
                            }
                            state.document = Some(PtrEqArc::new(updated));
                        }
                        row_start = vp.row_start;
                        state.viewport = Some(PtrEqArc::new(vp));
                        state.selected_cell = None;
                        state.selection_range = None;
                        state.selection_stats = None;
                    }
                    push_snapshot(&bridge, &mut state);
                }
            }
        }

        if let Some(sid) = active_session {
            let close_b = Arc::clone(&data_backend);
            let _ = crate::runtime::handle()
                .spawn(async move { close_b.close_data_session(sid).await })
                .await;
        }
    });

    slot
}
