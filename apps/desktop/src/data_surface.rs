//! Desktop Native Shell (`nsh`) Structured Data Surface host (`apps/desktop/src/data_surface.rs`).
//!
//! Mounts [`vibex_data_ui::DataWorkbenchRoot`] inside `apps/desktop` via
//! `nsh_platform_gpui::AppView`, executing commands off-thread against
//! [`BackendFacade::data`] (workspace & remote files) or a standalone local
//! [`vibex_data_viewer::DataService`] (read-only external files).

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use futures_util::StreamExt as _;
use gpui::{
    Context, Entity, EventEmitter, IntoElement, ParentElement as _, Render, Styled as _, Task,
    WeakEntity, Window, div,
};
use vibex_backend::{BackendError, BackendFacade};
use vibex_core::{
    DEFAULT_DATA_VIEWPORT_COLS, DEFAULT_DATA_VIEWPORT_ROWS, DataCellEdit, DataCsvExport,
    DataDocumentSnapshot, DataSessionId, DataSortDirection, DataSortSpec, DataSourceFormat,
    DataSqlQueryResult, DataViewport, ExecuteDataSqlRequest, ExportDataCsvRequest,
    OpenDataSessionRequest, ReadDataViewportRequest, SaveDataDocumentRequest,
    UpdateDataCellsRequest, WorkspaceId,
};
use vibex_data_ui::{
    DataActiveCell, DataBridge, DataContentPhase, DataSelectionStats, DataUiCommand,
    DataUiSnapshot, DataViewMode, DataWorkbenchRoot, PtrEqArc, clamp_data_zoom,
    compute_viewport_selection_stats,
};

use crate::locale;
use crate::nsh_host::{
    NshHostEnv, build_nsh_theme_palette, current_nsh_appearance, current_nsh_locale, mount_nsh_view,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DataSurfaceEvent {
    QuoteToChat {
        text: String,
    },
    SwitchToSource {
        path: String,
    },
    DirtyChanged {
        dirty: bool,
    },
    Saved {
        workspace_id: Option<WorkspaceId>,
        path: String,
    },
    OpenInSystemApp {
        path: String,
    },
}

impl EventEmitter<DataSurfaceEvent> for DataSurface {}

#[derive(Clone)]
enum DataDriver {
    Backend(Arc<BackendFacade>),
    Standalone(Arc<vibex_data_viewer::DataService>),
}

fn shared_standalone_data_service() -> Arc<vibex_data_viewer::DataService> {
    static INSTANCE: OnceLock<Arc<vibex_data_viewer::DataService>> = OnceLock::new();
    Arc::clone(INSTANCE.get_or_init(|| Arc::new(vibex_data_viewer::DataService::default())))
}

impl DataDriver {
    async fn open_session(
        &self,
        req: OpenDataSessionRequest,
    ) -> Result<DataDocumentSnapshot, BackendError> {
        match self {
            Self::Backend(facade) => facade.data().open_data_session(req).await,
            Self::Standalone(svc) => svc
                .open_session_async(req)
                .await
                .map_err(BackendError::from),
        }
    }

    async fn read_viewport(
        &self,
        req: ReadDataViewportRequest,
    ) -> Result<DataViewport, BackendError> {
        match self {
            Self::Backend(facade) => facade.data().read_data_viewport(req).await,
            Self::Standalone(svc) => svc
                .read_viewport_async(req)
                .await
                .map_err(BackendError::from),
        }
    }

    async fn execute_sql(
        &self,
        req: ExecuteDataSqlRequest,
    ) -> Result<DataSqlQueryResult, BackendError> {
        match self {
            Self::Backend(facade) => facade.data().execute_data_sql(req).await,
            Self::Standalone(svc) => svc.execute_sql_async(req).await.map_err(BackendError::from),
        }
    }

    async fn update_cells(
        &self,
        req: UpdateDataCellsRequest,
    ) -> Result<DataDocumentSnapshot, BackendError> {
        match self {
            Self::Backend(facade) => facade.data().update_data_cells(req).await,
            Self::Standalone(svc) => svc
                .update_cells_async(req)
                .await
                .map_err(BackendError::from),
        }
    }

    async fn save_document(
        &self,
        req: SaveDataDocumentRequest,
    ) -> Result<DataDocumentSnapshot, BackendError> {
        match self {
            Self::Backend(facade) => facade.data().save_data_document(req).await,
            Self::Standalone(svc) => svc
                .save_document_async(req)
                .await
                .map_err(BackendError::from),
        }
    }

    async fn export_csv(&self, req: ExportDataCsvRequest) -> Result<DataCsvExport, BackendError> {
        match self {
            Self::Backend(facade) => facade.data().export_data_csv(req).await,
            Self::Standalone(svc) => svc.export_csv_async(req).await.map_err(BackendError::from),
        }
    }

    async fn close_session(&self, session_id: DataSessionId) {
        match self {
            Self::Backend(facade) => {
                let _ = facade.data().close_data_session(session_id).await;
            }
            Self::Standalone(svc) => {
                svc.close_session_async(session_id).await;
            }
        }
    }
}

struct DataNshHostState {
    nsh_view: Entity<nsh_platform_gpui::AppView>,
    bridge: Arc<DataBridge>,
    env: NshHostEnv,
    _command_task: Task<()>,
}

pub struct DataSurface {
    driver: DataDriver,
    workspace_id: Option<WorkspaceId>,
    relative_path: String,
    local_path: Option<PathBuf>,
    display_title: String,
    phase: DataContentPhase,
    mode: DataViewMode,
    sidebar_open: bool,
    busy: bool,
    notice: Option<String>,
    zoom_percent: u16,
    delimiter_override: Option<char>,
    has_header_override: Option<bool>,
    active_session_id: Option<DataSessionId>,
    document: Option<PtrEqArc<DataDocumentSnapshot>>,
    viewport: Option<PtrEqArc<DataViewport>>,
    row_start: u64,
    filter_query: String,
    sort: Option<DataSortSpec>,
    sql_query: String,
    sql_result: Option<PtrEqArc<DataSqlQueryResult>>,
    sql_error: Option<String>,
    sql_running: bool,
    selected_cell: Option<DataActiveCell>,
    selection_range: Option<(u64, usize, u64, usize)>,
    selection_stats: Option<DataSelectionStats>,
    snapshot_dirty: bool,
    nsh_host: Option<DataNshHostState>,
    _active_task: Option<Task<()>>,
}

impl DataSurface {
    pub fn new_with_backend(
        backend: BackendFacade,
        workspace_id: Option<WorkspaceId>,
        relative_path: String,
        local_path: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) -> Self {
        let title = Path::new(&relative_path)
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| !n.is_empty())
            .unwrap_or(&relative_path)
            .to_string();
        let mut this = Self {
            driver: DataDriver::Backend(Arc::new(backend)),
            workspace_id,
            relative_path,
            local_path,
            display_title: title,
            phase: DataContentPhase::Loading,
            mode: DataViewMode::Data,
            sidebar_open: false,
            busy: true,
            notice: None,
            zoom_percent: 100,
            delimiter_override: None,
            has_header_override: None,
            active_session_id: None,
            document: None,
            viewport: None,
            row_start: 0,
            filter_query: String::new(),
            sort: None,
            sql_query: String::new(),
            sql_result: None,
            sql_error: None,
            sql_running: false,
            selected_cell: None,
            selection_range: None,
            selection_stats: None,
            snapshot_dirty: true,
            nsh_host: None,
            _active_task: None,
        };
        this.open_document(cx);
        this
    }

    pub fn new_local_external(local_path: PathBuf, cx: &mut Context<Self>) -> Self {
        let path_str = local_path.to_string_lossy().replace('\\', "/");
        let title = local_path
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| !n.is_empty())
            .unwrap_or(&path_str)
            .to_string();
        let mut this = Self {
            driver: DataDriver::Standalone(shared_standalone_data_service()),
            workspace_id: None,
            relative_path: path_str,
            local_path: Some(local_path),
            display_title: title,
            phase: DataContentPhase::Loading,
            mode: DataViewMode::Data,
            sidebar_open: false,
            busy: true,
            notice: None,
            zoom_percent: 100,
            delimiter_override: None,
            has_header_override: None,
            active_session_id: None,
            document: None,
            viewport: None,
            row_start: 0,
            filter_query: String::new(),
            sort: None,
            sql_query: String::new(),
            sql_result: None,
            sql_error: None,
            sql_running: false,
            selected_cell: None,
            selection_range: None,
            selection_stats: None,
            snapshot_dirty: true,
            nsh_host: None,
            _active_task: None,
        };
        this.open_document(cx);
        this
    }

    pub fn is_dirty(&self) -> bool {
        self.document.as_ref().is_some_and(|d| d.dirty)
    }

    pub fn release_resources(&mut self, cx: &mut Context<Self>) {
        self._active_task = None;
        if let Some(host) = self.nsh_host.take() {
            host.nsh_view.read(cx).stop();
        }
        if let Some(sid) = self.active_session_id.take() {
            let driver = self.driver.clone();
            gpui_tokio::Tokio::spawn(cx, async move {
                driver.close_session(sid).await;
            })
            .detach();
        }
    }

    fn mark_dirty(&mut self, cx: &mut Context<Self>) {
        self.snapshot_dirty = true;
        cx.notify();
    }

    fn open_document(&mut self, cx: &mut Context<Self>) {
        if let Some(prev) = self.active_session_id.take() {
            let close_driver = self.driver.clone();
            gpui_tokio::Tokio::spawn(cx, async move {
                close_driver.close_session(prev).await;
            })
            .detach();
        }
        self.phase = DataContentPhase::Loading;
        self.busy = true;
        self.row_start = 0;
        self.sort = None;
        self.selected_cell = None;
        self.selection_range = None;
        self.selection_stats = None;
        self.mark_dirty(cx);

        let driver = self.driver.clone();
        let req = OpenDataSessionRequest {
            workspace_id: self.workspace_id.clone(),
            path: self.relative_path.clone(),
            delimiter_override: self.delimiter_override,
            has_header: self.has_header_override,
            encoding_override: None,
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let doc = driver.open_session(req).await?;
            let vp = driver
                .read_viewport(ReadDataViewportRequest {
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
            Ok::<_, BackendError>((doc, vp))
        });

        self._active_task = Some(cx.spawn(async move |entity: WeakEntity<Self>, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                this.busy = false;
                match outcome {
                    Ok(Ok((doc, vp))) => {
                        this.active_session_id = Some(doc.session_id.clone());
                        if doc.format == DataSourceFormat::Sqlite
                            && this.sql_query.is_empty()
                            && !doc.active_relation.is_empty()
                        {
                            this.sql_query = format!(
                                "SELECT * FROM \"{}\" LIMIT 100",
                                doc.active_relation.replace('"', "\"\"")
                            );
                            this.sidebar_open = true;
                        }
                        this.document = Some(PtrEqArc::new(doc));
                        this.viewport = Some(PtrEqArc::new(vp));
                        this.phase = DataContentPhase::Ready;
                    }
                    Ok(Err(err)) => {
                        this.phase = DataContentPhase::Error {
                            code: err.code,
                            message: err.message,
                        };
                    }
                    Err(err) => {
                        this.phase = DataContentPhase::Error {
                            code: "data_open_task_failed".into(),
                            message: err.to_string(),
                        };
                    }
                }
                this.mark_dirty(cx);
            });
        }));
    }

    fn reload_viewport(&mut self, relation_override: Option<String>, cx: &mut Context<Self>) {
        let Some(session_id) = self.active_session_id.clone() else {
            return;
        };
        let relation = relation_override.or_else(|| {
            self.document
                .as_ref()
                .map(|d| d.active_relation.clone())
                .filter(|r| !r.is_empty())
        });
        let driver = self.driver.clone();
        let req = ReadDataViewportRequest {
            session_id,
            relation: relation.clone(),
            row_start: self.row_start,
            row_count: DEFAULT_DATA_VIEWPORT_ROWS,
            col_start: 0,
            col_count: DEFAULT_DATA_VIEWPORT_COLS,
            sort: self.sort,
            filter: (!self.filter_query.trim().is_empty()).then(|| self.filter_query.clone()),
        };
        self.busy = true;
        self.mark_dirty(cx);

        let runner = gpui_tokio::Tokio::spawn(cx, async move { driver.read_viewport(req).await });
        self._active_task = Some(cx.spawn(async move |entity: WeakEntity<Self>, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                this.busy = false;
                match outcome {
                    Ok(Ok(vp)) => {
                        if let Some(doc_arc) = this.document.as_ref()
                            && !vp.relation.is_empty()
                            && doc_arc.active_relation != vp.relation
                        {
                            let mut updated = (**doc_arc).clone();
                            updated.active_relation = vp.relation.clone();
                            updated.columns = vp.columns.clone();
                            updated.total_rows = vp.total_rows;
                            if let Some(rel_meta) =
                                updated.relations.iter().find(|r| r.name == vp.relation)
                            {
                                updated.schema_ddl = rel_meta.sql_definition.clone();
                            }
                            this.document = Some(PtrEqArc::new(updated));
                        }
                        this.row_start = vp.row_start;
                        this.viewport = Some(PtrEqArc::new(vp));
                        this.selected_cell = None;
                        this.selection_range = None;
                        this.selection_stats = None;
                    }
                    Ok(Err(err)) => {
                        this.notice = Some(format!("{}: {}", err.code, err.message));
                    }
                    Err(err) => {
                        this.notice = Some(locale::text_filled(
                            "Viewport load failed: {error}",
                            "视口加载失败：{error}",
                            "檢視區載入失敗：{error}",
                            &[("error", err.to_string())],
                        ));
                    }
                }
                this.mark_dirty(cx);
            });
        }));
    }

    fn execute_sql_query(&mut self, sql: String, cx: &mut Context<Self>) {
        let Some(session_id) = self.active_session_id.clone() else {
            return;
        };
        self.sql_query = sql.clone();
        self.sql_error = None;
        self.sql_running = true;
        self.mark_dirty(cx);

        let driver = self.driver.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            driver
                .execute_sql(ExecuteDataSqlRequest {
                    session_id,
                    sql,
                    limit: None,
                })
                .await
        });

        self._active_task = Some(cx.spawn(async move |entity: WeakEntity<Self>, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                this.sql_running = false;
                match outcome {
                    Ok(Ok(res)) => {
                        this.sql_result = Some(PtrEqArc::new(res));
                        this.sql_error = None;
                    }
                    Ok(Err(err)) => {
                        this.sql_error = Some(err.message);
                    }
                    Err(err) => {
                        this.sql_error = Some(err.to_string());
                    }
                }
                this.mark_dirty(cx);
            });
        }));
    }

    fn commit_cell_edit(&mut self, row: u64, col: usize, value: String, cx: &mut Context<Self>) {
        let Some(session_id) = self.active_session_id.clone() else {
            return;
        };
        let driver = self.driver.clone();
        let row_start = self.row_start;
        let sort = self.sort;
        let filter = (!self.filter_query.trim().is_empty()).then(|| self.filter_query.clone());
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let doc = driver
                .update_cells(UpdateDataCellsRequest {
                    session_id: session_id.clone(),
                    edits: vec![DataCellEdit { row, col, value }],
                })
                .await?;
            let vp = driver
                .read_viewport(ReadDataViewportRequest {
                    session_id,
                    relation: None,
                    row_start,
                    row_count: DEFAULT_DATA_VIEWPORT_ROWS,
                    col_start: 0,
                    col_count: DEFAULT_DATA_VIEWPORT_COLS,
                    sort,
                    filter,
                })
                .await?;
            Ok::<_, BackendError>((doc, vp))
        });

        self._active_task = Some(cx.spawn(async move |entity: WeakEntity<Self>, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                match outcome {
                    Ok(Ok((doc, vp))) => {
                        let dirty = doc.dirty;
                        this.document = Some(PtrEqArc::new(doc));
                        this.viewport = Some(PtrEqArc::new(vp));
                        cx.emit(DataSurfaceEvent::DirtyChanged { dirty });
                    }
                    Ok(Err(err)) => {
                        this.notice = Some(format!("{}: {}", err.code, err.message));
                    }
                    Err(err) => {
                        this.notice = Some(err.to_string());
                    }
                }
                this.mark_dirty(cx);
            });
        }));
    }

    pub fn save_document(&mut self, cx: &mut Context<Self>) {
        let Some(session_id) = self.active_session_id.clone() else {
            return;
        };
        let driver = self.driver.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            driver
                .save_document(SaveDataDocumentRequest { session_id })
                .await
        });

        self._active_task = Some(cx.spawn(async move |entity: WeakEntity<Self>, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                match outcome {
                    Ok(Ok(doc)) => {
                        let ws_id = doc.workspace_id.clone();
                        let path = doc.path.clone();
                        this.document = Some(PtrEqArc::new(doc));
                        this.notice = Some(locale::text("Saved", "已保存", "已儲存").to_string());
                        cx.emit(DataSurfaceEvent::DirtyChanged { dirty: false });
                        cx.emit(DataSurfaceEvent::Saved {
                            workspace_id: ws_id,
                            path,
                        });
                    }
                    Ok(Err(err)) => {
                        this.notice = Some(format!("{}: {}", err.code, err.message));
                    }
                    Err(err) => {
                        this.notice = Some(err.to_string());
                    }
                }
                this.mark_dirty(cx);
            });
        }));
    }

    fn export_csv(&mut self, from_sql: bool, cx: &mut Context<Self>) {
        let Some(session_id) = self.active_session_id.clone() else {
            return;
        };
        let driver = self.driver.clone();
        let relation = self
            .document
            .as_ref()
            .map(|d| d.active_relation.clone())
            .filter(|r| !r.is_empty());
        let sql = from_sql
            .then(|| self.sql_query.clone())
            .filter(|q| !q.trim().is_empty());
        let start_dir = self
            .local_path
            .as_ref()
            .and_then(|p| p.parent().map(Path::to_path_buf));

        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            driver
                .export_csv(ExportDataCsvRequest {
                    session_id,
                    relation,
                    sql,
                    max_rows: None,
                })
                .await
        });

        cx.spawn(async move |entity: WeakEntity<Self>, cx| {
            let export = match runner.await {
                Ok(Ok(exp)) => exp,
                Ok(Err(err)) => {
                    let _ = entity.update(cx, |this, cx| {
                        this.notice = Some(format!("{}: {}", err.code, err.message));
                        this.mark_dirty(cx);
                    });
                    return;
                }
                Err(err) => {
                    let _ = entity.update(cx, |this, cx| {
                        this.notice = Some(err.to_string());
                        this.mark_dirty(cx);
                    });
                    return;
                }
            };

            let mut dialog = rfd::AsyncFileDialog::new()
                .set_file_name(&export.suggested_name)
                .add_filter("CSV", &["csv"]);
            if let Some(dir) = start_dir {
                dialog = dialog.set_directory(dir);
            }
            let Some(picked) = dialog.save_file().await else {
                return;
            };
            let write_res = std::fs::write(picked.path(), export.csv_text.as_bytes());
            let _ = entity.update(cx, |this, cx| {
                match write_res {
                    Ok(()) => {
                        this.notice = Some(
                            locale::text("Exported CSV", "已导出 CSV", "已匯出 CSV").to_string(),
                        );
                    }
                    Err(err) => {
                        this.notice = Some(locale::text_filled(
                            "Failed to export CSV: {error}",
                            "导出 CSV 失败：{error}",
                            "匯出 CSV 失敗：{error}",
                            &[("error", err.to_string())],
                        ));
                    }
                }
                this.mark_dirty(cx);
            });
        })
        .detach();
    }

    fn handle_nsh_command(&mut self, cmd: DataUiCommand, cx: &mut Context<Self>) {
        match cmd {
            DataUiCommand::SetMode(mode) => {
                self.mode = mode;
                self.mark_dirty(cx);
            }
            DataUiCommand::SwitchToSource => {
                cx.emit(DataSurfaceEvent::SwitchToSource {
                    path: self.relative_path.clone(),
                });
            }
            DataUiCommand::ToggleSidebar => {
                self.sidebar_open = !self.sidebar_open;
                self.mark_dirty(cx);
            }
            DataUiCommand::SelectRelation(rel) => {
                self.row_start = 0;
                self.sort = None;
                self.filter_query.clear();
                self.reload_viewport(Some(rel), cx);
            }
            DataUiCommand::StepPage { forward } => {
                let page_size = DEFAULT_DATA_VIEWPORT_ROWS as u64;
                let total = self
                    .viewport
                    .as_ref()
                    .map(|v| v.filtered_total_rows)
                    .unwrap_or(0);
                if forward {
                    let next = self.row_start.saturating_add(page_size);
                    if next < total {
                        self.row_start = next;
                        self.reload_viewport(None, cx);
                    }
                } else if self.row_start > 0 {
                    self.row_start = self.row_start.saturating_sub(page_size);
                    self.reload_viewport(None, cx);
                }
            }
            DataUiCommand::ApplyFilter(query) => {
                self.filter_query = query;
                self.row_start = 0;
                self.reload_viewport(None, cx);
            }
            DataUiCommand::ToggleSortColumn(col_index) => {
                self.sort = match self.sort {
                    Some(spec)
                        if spec.column_index == col_index
                            && spec.direction == DataSortDirection::Asc =>
                    {
                        Some(DataSortSpec {
                            column_index: col_index,
                            direction: DataSortDirection::Desc,
                        })
                    }
                    Some(spec)
                        if spec.column_index == col_index
                            && spec.direction == DataSortDirection::Desc =>
                    {
                        None
                    }
                    _ => Some(DataSortSpec {
                        column_index: col_index,
                        direction: DataSortDirection::Asc,
                    }),
                };
                self.row_start = 0;
                self.reload_viewport(None, cx);
            }
            DataUiCommand::ClearSort => {
                self.sort = None;
                self.row_start = 0;
                self.reload_viewport(None, cx);
            }
            DataUiCommand::SetDelimiter(delim) => {
                self.delimiter_override = Some(delim);
                self.open_document(cx);
            }
            DataUiCommand::ToggleHasHeader => {
                let current = self.document.as_ref().is_none_or(|d| d.has_header);
                self.has_header_override = Some(!current);
                self.open_document(cx);
            }
            DataUiCommand::SelectCell { row, col } => {
                if let Some(vp) = self.viewport.as_ref() {
                    let local_r = row.saturating_sub(vp.row_start) as usize;
                    let local_c = col.saturating_sub(vp.col_start);
                    let col_name = vp
                        .columns
                        .get(local_c)
                        .map(|c| c.name.clone())
                        .unwrap_or_else(|| format!("col_{col}"));
                    let cell = vp.rows.get(local_r).and_then(|r| r.get(local_c));
                    self.selected_cell = Some(DataActiveCell {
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
                    self.selection_range = Some((row, col, row, col));
                    self.selection_stats = compute_viewport_selection_stats(vp, row, col, row, col);
                    self.mark_dirty(cx);
                }
            }
            DataUiCommand::SelectRange { r1, c1, r2, c2 } => {
                if let Some(vp) = self.viewport.as_ref() {
                    self.selection_range = Some((r1, c1, r2, c2));
                    self.selection_stats = compute_viewport_selection_stats(vp, r1, c1, r2, c2);
                    let local_r = r1.saturating_sub(vp.row_start) as usize;
                    let local_c = c1.saturating_sub(vp.col_start);
                    let col_name = vp
                        .columns
                        .get(local_c)
                        .map(|c| c.name.clone())
                        .unwrap_or_else(|| format!("col_{c1}"));
                    let cell = vp.rows.get(local_r).and_then(|r| r.get(local_c));
                    self.selected_cell = Some(DataActiveCell {
                        row: r1,
                        col: c1,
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
                    self.mark_dirty(cx);
                }
            }
            DataUiCommand::UpdateCellValue { row, col, value } => {
                self.commit_cell_edit(row, col, value, cx);
            }
            DataUiCommand::Save => {
                self.save_document(cx);
            }
            DataUiCommand::ExecuteSql(sql) => {
                self.execute_sql_query(sql, cx);
            }
            DataUiCommand::ExportCsv { from_sql } => {
                self.export_csv(from_sql, cx);
            }
            DataUiCommand::QuoteSelectionToChat => {
                let snap = self.build_snapshot(0, cx);
                if let Some(anchor) = snap.format_quote_anchor() {
                    cx.emit(DataSurfaceEvent::QuoteToChat {
                        text: format!("{anchor} "),
                    });
                }
            }
            DataUiCommand::SetZoomPercent(z) => {
                self.zoom_percent = clamp_data_zoom(z);
                self.mark_dirty(cx);
            }
            DataUiCommand::ResetZoom => {
                self.zoom_percent = 100;
                self.mark_dirty(cx);
            }
            DataUiCommand::OpenInSystemApp => {
                cx.emit(DataSurfaceEvent::OpenInSystemApp {
                    path: self.relative_path.clone(),
                });
            }
            DataUiCommand::RetryLoad => {
                self.open_document(cx);
            }
            DataUiCommand::DismissNotice => {
                self.notice = None;
                self.mark_dirty(cx);
            }
        }
    }

    fn build_snapshot(&self, revision: u64, cx: &Context<Self>) -> Arc<DataUiSnapshot> {
        let palette = build_nsh_theme_palette(cx);
        let dark_mode = palette.dark;
        Arc::new(DataUiSnapshot {
            revision,
            locale: current_nsh_locale(),
            dark_mode,
            theme_palette: Some(palette),
            appearance: current_nsh_appearance(crate::motion::reduced_motion(cx), cx),
            compact_mode: false,
            phase: self.phase.clone(),
            mode: self.mode,
            sidebar_open: self.sidebar_open,
            display_title: self.display_title.clone(),
            relative_path: Some(self.relative_path.clone()),
            system_open_available: self.local_path.is_some(),
            busy: self.busy,
            notice: self.notice.clone(),
            zoom_percent: self.zoom_percent,
            document: self.document.clone(),
            viewport: self.viewport.clone(),
            filter_query: self.filter_query.clone(),
            sort: self.sort,
            sql_query: self.sql_query.clone(),
            sql_result: self.sql_result.clone(),
            sql_error: self.sql_error.clone(),
            sql_running: self.sql_running,
            selected_cell: self.selected_cell.clone(),
            selection_range: self.selection_range,
            selection_stats: self.selection_stats.clone(),
        })
    }

    fn ensure_nsh_host(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .nsh_host
            .as_ref()
            .is_some_and(|host| host.env.needs_font_table_reset(cx))
            && let Some(old_host) = self.nsh_host.take()
        {
            old_host.nsh_view.read(cx).stop();
        }

        let reduced_motion = crate::motion::reduced_motion(cx);
        if self.nsh_host.is_none() {
            let initial = self.build_snapshot(1, cx);
            let (bridge, mut command_rx) = DataBridge::new(initial);
            bridge.set_reduced_motion(reduced_motion);

            let (nsh_view, env) = mount_nsh_view::<DataWorkbenchRoot, _, _>(
                "ai.vibex.data",
                Arc::clone(&bridge),
                reduced_motion,
                false,
                window,
                cx,
            );

            let command_task = cx.spawn(async move |this, cx| {
                while let Some(cmd) = command_rx.next().await {
                    let alive = this.update(cx, |this, cx| {
                        this.handle_nsh_command(cmd, cx);
                    });
                    if alive.is_err() {
                        break;
                    }
                }
            });

            self.snapshot_dirty = false;
            self.nsh_host = Some(DataNshHostState {
                nsh_view,
                bridge,
                env,
                _command_task: command_task,
            });
        } else {
            let mut env_changed = false;
            if let Some(host) = self.nsh_host.as_mut() {
                host.bridge.set_reduced_motion(reduced_motion);
                env_changed = host.env.sync(&host.nsh_view, reduced_motion, cx);
            }
            if self.snapshot_dirty || env_changed {
                let next_rev = self
                    .nsh_host
                    .as_mut()
                    .map(|h| h.env.next_revision())
                    .unwrap_or(1);
                let next_snapshot = self.build_snapshot(next_rev, cx);
                if let Some(host) = self.nsh_host.as_mut() {
                    host.bridge.push_snapshot(next_snapshot);
                }
                self.snapshot_dirty = false;
            }
        }
    }
}

impl Render for DataSurface {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_nsh_host(window, cx);
        let nsh_view = self
            .nsh_host
            .as_ref()
            .map(|host| host.nsh_view.clone())
            .expect("ensure_nsh_host initializes nsh_view");
        div().size_full().min_h_0().min_w_0().child(nsh_view)
    }
}
