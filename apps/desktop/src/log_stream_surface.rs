//! Desktop Native Shell (`nsh`) Spatial Large Text / Log Stream host (`apps/desktop/src/log_stream_surface.rs`).
//!
//! Mounts [`vibex_inspect_ui::LogStreamWorkbenchRoot`] inside `apps/desktop` via
//! `nsh_platform_gpui::AppView`, streaming bounded (`<= 500` lines/RPC) windows
//! off-thread from [`BackendFacade::file`] or directly from disk via
//! [`vibex_fs::read_local_lines_window`].

use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures_util::StreamExt as _;
use gpui::{
    Context, Entity, EventEmitter, IntoElement, ParentElement as _, Render, Styled as _, Task,
    WeakEntity, Window, div,
};
use vibex_backend::{BackendError, BackendFacade};
use vibex_core::{
    FILE_LINES_WINDOW_DEFAULT_LINES, FileEncoding, FileLinesWindowRequest, FileLinesWindowResponse,
    FileStreamLine, WorkspaceId,
};
use vibex_inspect_ui::{
    LogStreamBridge, LogStreamContentPhase, LogStreamUiCommand, LogStreamUiSnapshot,
    LogStreamWorkbenchRoot, PtrEqArc, clamp_inspect_zoom,
};

use crate::locale;
use crate::nsh_host::{NshHostEnv, build_nsh_theme_palette, current_nsh_locale, mount_nsh_view};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogStreamSurfaceEvent {
    QuoteToChat { text: String },
    OpenInSystemApp { path: String },
}

impl EventEmitter<LogStreamSurfaceEvent> for LogStreamSurface {}

#[derive(Clone)]
enum LogStreamDriver {
    Backend(Arc<BackendFacade>),
    LocalExternal(PathBuf),
}

impl LogStreamDriver {
    async fn read_window(
        &self,
        workspace_id: Option<WorkspaceId>,
        relative_path: String,
        req: FileLinesWindowRequest,
    ) -> Result<FileLinesWindowResponse, BackendError> {
        match self {
            Self::Backend(facade) => {
                let mut req = req;
                req.workspace_id = workspace_id.ok_or_else(|| {
                    BackendError::unsupported(
                        "workspace_not_selected",
                        locale::text(
                            "Select a workspace before streaming log files",
                            "流式查看日志文件前请先选择工作区",
                            "串流檢視日誌檔案前請先選擇工作區",
                        ),
                    )
                })?;
                facade.file().read_file_lines_window(req).await
            }
            Self::LocalExternal(abs_path) => {
                let path = abs_path.clone();
                let display = relative_path.clone();
                tokio::task::spawn_blocking(move || {
                    vibex_fs::read_local_lines_window(&path, WorkspaceId::default(), &display, &req)
                })
                .await
                .map_err(|err| BackendError::failed("log_stream_join_error", err.to_string()))?
                .map_err(BackendError::from)
            }
        }
    }
}

struct LogStreamNshHostState {
    nsh_view: Entity<nsh_platform_gpui::AppView>,
    bridge: Arc<LogStreamBridge>,
    env: NshHostEnv,
    _command_task: Task<()>,
}

pub struct LogStreamSurface {
    driver: LogStreamDriver,
    workspace_id: Option<WorkspaceId>,
    relative_path: String,
    local_path: Option<PathBuf>,
    display_title: String,
    phase: LogStreamContentPhase,
    file_size_bytes: u64,
    encoding: FileEncoding,
    start_line: u64,
    end_line: u64,
    estimated_total_lines: Option<u64>,
    has_more: bool,
    from_tail: bool,
    filter_active: bool,
    filter_query: String,
    lines: PtrEqArc<Vec<FileStreamLine>>,
    selected_start_line: Option<u64>,
    selected_end_line: Option<u64>,
    zoom_percent: u16,
    notice: Option<String>,
    snapshot_dirty: bool,
    nsh_host: Option<LogStreamNshHostState>,
    _active_task: Option<Task<()>>,
}

impl LogStreamSurface {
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
            driver: LogStreamDriver::Backend(Arc::new(backend)),
            workspace_id,
            relative_path,
            local_path,
            display_title: title,
            phase: LogStreamContentPhase::Loading,
            file_size_bytes: 0,
            encoding: FileEncoding::Utf8,
            start_line: 1,
            end_line: 1,
            estimated_total_lines: None,
            has_more: false,
            from_tail: false,
            filter_active: false,
            filter_query: String::new(),
            lines: PtrEqArc::new(Vec::new()),
            selected_start_line: None,
            selected_end_line: None,
            zoom_percent: 100,
            notice: None,
            snapshot_dirty: true,
            nsh_host: None,
            _active_task: None,
        };
        this.load_window(1, false, cx);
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
            driver: LogStreamDriver::LocalExternal(local_path.clone()),
            workspace_id: None,
            relative_path: path_str,
            local_path: Some(local_path),
            display_title: title,
            phase: LogStreamContentPhase::Loading,
            file_size_bytes: 0,
            encoding: FileEncoding::Utf8,
            start_line: 1,
            end_line: 1,
            estimated_total_lines: None,
            has_more: false,
            from_tail: false,
            filter_active: false,
            filter_query: String::new(),
            lines: PtrEqArc::new(Vec::new()),
            selected_start_line: None,
            selected_end_line: None,
            zoom_percent: 100,
            notice: None,
            snapshot_dirty: true,
            nsh_host: None,
            _active_task: None,
        };
        this.load_window(1, false, cx);
        this
    }

    pub fn release_resources(&mut self, cx: &mut Context<Self>) {
        self._active_task = None;
        if let Some(host) = self.nsh_host.take() {
            host.nsh_view.read(cx).stop();
        }
    }

    fn load_window(&mut self, start_line: u64, from_tail: bool, cx: &mut Context<Self>) {
        self.phase = LogStreamContentPhase::Loading;
        self.notice = None;
        self.snapshot_dirty = true;
        cx.notify();

        let driver = self.driver.clone();
        let ws = self.workspace_id.clone();
        let rel = self.relative_path.clone();
        let filter = (!self.filter_query.trim().is_empty()).then(|| self.filter_query.clone());
        let req = FileLinesWindowRequest {
            workspace_id: ws.clone().unwrap_or_default(),
            path: rel.clone(),
            start_line: start_line.max(1),
            line_count: FILE_LINES_WINDOW_DEFAULT_LINES,
            from_tail,
            filter_query: filter,
            encoding_override: None,
        };

        let runner =
            gpui_tokio::Tokio::spawn(cx, async move { driver.read_window(ws, rel, req).await });

        self._active_task = Some(cx.spawn(async move |entity: WeakEntity<Self>, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                match outcome {
                    Ok(Ok(win)) => {
                        this.file_size_bytes = win.file_size_bytes;
                        this.encoding = win.encoding;
                        this.start_line = win.start_line;
                        this.end_line = win.end_line;
                        this.estimated_total_lines = win.estimated_total_lines;
                        this.has_more = win.has_more;
                        this.from_tail = win.from_tail;
                        this.filter_active = win.filter_active;
                        this.lines = PtrEqArc::new(win.lines);
                        this.selected_start_line = None;
                        this.selected_end_line = None;
                        this.phase = LogStreamContentPhase::Ready;
                    }
                    Ok(Err(err)) => {
                        this.phase = LogStreamContentPhase::Error(err.message);
                    }
                    Err(_) => {
                        this.phase = LogStreamContentPhase::Error(
                            locale::text(
                                "Log stream task stopped unexpectedly",
                                "日志流任务意外中断",
                                "日誌串流任務意外中斷",
                            )
                            .to_string(),
                        );
                    }
                }
                this.snapshot_dirty = true;
                cx.notify();
            });
        }));
    }

    fn handle_command(&mut self, cmd: LogStreamUiCommand, cx: &mut Context<Self>) {
        let step = FILE_LINES_WINDOW_DEFAULT_LINES as u64;
        match cmd {
            LogStreamUiCommand::JumpHead => self.load_window(1, false, cx),
            LogStreamUiCommand::JumpTail => {
                self.filter_query.clear();
                self.load_window(1, true, cx);
            }
            LogStreamUiCommand::PrevWindow => {
                let target = self.start_line.saturating_sub(step).max(1);
                self.load_window(target, false, cx);
            }
            LogStreamUiCommand::NextWindow => {
                if self.has_more {
                    let target = self.end_line.saturating_add(1);
                    self.load_window(target, false, cx);
                }
            }
            LogStreamUiCommand::JumpToLine(line) => {
                self.load_window(line.max(1), false, cx);
            }
            LogStreamUiCommand::ApplyFilter(query) => {
                self.filter_query = query.trim().to_string();
                self.load_window(1, false, cx);
            }
            LogStreamUiCommand::ClearFilter => {
                self.filter_query.clear();
                self.load_window(self.start_line.max(1), false, cx);
            }
            LogStreamUiCommand::SelectLine(line_no) => {
                match (self.selected_start_line, self.selected_end_line) {
                    (Some(s), Some(e)) if s == e && s != line_no => {
                        self.selected_start_line = Some(s.min(line_no));
                        self.selected_end_line = Some(s.max(line_no));
                    }
                    _ => {
                        self.selected_start_line = Some(line_no);
                        self.selected_end_line = Some(line_no);
                    }
                }
                self.snapshot_dirty = true;
                cx.notify();
            }
            LogStreamUiCommand::Refresh => {
                self.load_window(self.start_line.max(1), self.from_tail, cx);
            }
            LogStreamUiCommand::SetZoom(zoom) => {
                self.zoom_percent = clamp_inspect_zoom(zoom);
                self.snapshot_dirty = true;
                cx.notify();
            }
            LogStreamUiCommand::ResetZoom => {
                self.zoom_percent = 100;
                self.snapshot_dirty = true;
                cx.notify();
            }
            LogStreamUiCommand::QuoteSelection => {
                let snap = self.build_snapshot(cx);
                let anchor = snap.active_anchor();
                cx.emit(LogStreamSurfaceEvent::QuoteToChat { text: anchor });
                self.notice = Some(
                    locale::text(
                        "Quoted log lines to chat",
                        "已引用日志行到对话",
                        "已引用日誌行到對話",
                    )
                    .to_string(),
                );
                self.snapshot_dirty = true;
                cx.notify();
            }
            LogStreamUiCommand::OpenInSystemApp => {
                let target = self
                    .local_path
                    .as_ref()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_else(|| self.relative_path.clone());
                cx.emit(LogStreamSurfaceEvent::OpenInSystemApp { path: target });
            }
            LogStreamUiCommand::DismissNotice => {
                self.notice = None;
                self.snapshot_dirty = true;
                cx.notify();
            }
            LogStreamUiCommand::Retry => {
                self.load_window(self.start_line.max(1), self.from_tail, cx);
            }
        }
    }

    fn build_snapshot(&self, cx: &Context<Self>) -> Arc<LogStreamUiSnapshot> {
        let palette = build_nsh_theme_palette(cx);
        Arc::new(LogStreamUiSnapshot {
            display_title: self.display_title.clone(),
            file_path: self.relative_path.clone(),
            dark_mode: palette.dark,
            theme_palette: Some(palette),
            locale: current_nsh_locale(),
            compact_mode: false,
            phase: self.phase.clone(),
            file_size_bytes: self.file_size_bytes,
            encoding: self.encoding,
            start_line: self.start_line,
            end_line: self.end_line,
            estimated_total_lines: self.estimated_total_lines,
            has_more: self.has_more,
            from_tail: self.from_tail,
            filter_active: self.filter_active,
            filter_query: self.filter_query.clone(),
            lines: self.lines.clone(),
            selected_start_line: self.selected_start_line,
            selected_end_line: self.selected_end_line,
            zoom_percent: self.zoom_percent,
            can_open_in_system_app: self.local_path.is_some(),
            notice: self.notice.clone(),
        })
    }

    fn ensure_nsh_host(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(host) = self.nsh_host.as_ref()
            && host.env.needs_font_table_reset(cx)
            && let Some(old) = self.nsh_host.take()
        {
            old.nsh_view.read(cx).stop();
        }
        if self.nsh_host.is_none() {
            let reduced_motion = crate::motion::reduced_motion(cx);
            let initial = self.build_snapshot(cx);
            let (bridge, mut cmd_rx) = LogStreamBridge::new(initial);
            let (nsh_view, env) = mount_nsh_view::<LogStreamWorkbenchRoot, LogStreamBridge, Self>(
                "vibex-log-stream-workbench",
                Arc::clone(&bridge),
                reduced_motion,
                false,
                window,
                cx,
            );
            let command_task = cx.spawn(async move |entity: WeakEntity<Self>, cx| {
                while let Some(cmd) = cmd_rx.next().await {
                    let keep_going = entity
                        .update(cx, |this, cx| {
                            this.handle_command(cmd, cx);
                        })
                        .is_ok();
                    if !keep_going {
                        break;
                    }
                }
            });
            self.nsh_host = Some(LogStreamNshHostState {
                nsh_view,
                bridge,
                env,
                _command_task: command_task,
            });
            self.snapshot_dirty = false;
        }
    }
}

impl Render for LogStreamSurface {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_nsh_host(window, cx);
        let reduced_motion = crate::motion::reduced_motion(cx);
        let should_push = if let Some(host) = self.nsh_host.as_mut() {
            host.bridge.set_reduced_motion(reduced_motion);
            let env_changed = host.env.sync(&host.nsh_view, reduced_motion, cx);
            self.snapshot_dirty || env_changed
        } else {
            false
        };
        if should_push {
            let snapshot = self.build_snapshot(cx);
            if let Some(host) = self.nsh_host.as_ref() {
                host.bridge.push_snapshot(snapshot);
            }
            self.snapshot_dirty = false;
        }

        if let Some(host) = self.nsh_host.as_ref() {
            div().size_full().child(host.nsh_view.clone())
        } else {
            div().size_full()
        }
    }
}
