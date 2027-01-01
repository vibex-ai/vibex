//! Desktop Native Shell (`nsh`) Spatial Archive Surface host (`apps/desktop/src/archive_surface.rs`).
//!
//! Mounts [`vibex_archive_ui::ArchiveWorkbenchRoot`] inside `apps/desktop` via
//! `nsh_platform_gpui::AppView`, executing archive inspection and safe workspace
//! extraction off-thread against [`BackendFacade::archive`] (workspace & remote
//! files) or a standalone local [`vibex_archive_viewer::ArchiveService`] (read-only
//! external archives).

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use futures_util::StreamExt as _;
use gpui::{
    Context, Entity, EventEmitter, IntoElement, ParentElement as _, Render, Styled as _, Task,
    WeakEntity, Window, div,
};
use vibex_archive_ui::{
    ArchiveBridge, ArchiveContentPhase, ArchiveUiCommand, ArchiveUiSnapshot, ArchiveWorkbenchRoot,
    PtrEqArc, clamp_archive_zoom, format_human_bytes,
};
use vibex_backend::{BackendError, BackendFacade};
use vibex_core::{
    ArchiveDocumentSnapshot, ArchiveEntryKind, ArchiveEntryPreview, ArchiveSessionId,
    ExtractArchiveRequest, ExtractArchiveResult, OpenArchiveSessionRequest,
    ReadArchiveEntryRequest, WorkspaceId,
};

use crate::locale;
use crate::nsh_host::{
    NshHostEnv, build_nsh_theme_palette, current_nsh_appearance, current_nsh_locale, mount_nsh_view,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArchiveSurfaceEvent {
    QuoteToChat { text: String },
    OpenInSystemApp { path: String },
    Extracted { destination_dir: String },
}

impl EventEmitter<ArchiveSurfaceEvent> for ArchiveSurface {}

#[derive(Clone)]
enum ArchiveDriver {
    Backend(Arc<BackendFacade>),
    Standalone(Arc<vibex_archive_viewer::ArchiveService>),
}

fn shared_standalone_archive_service() -> Arc<vibex_archive_viewer::ArchiveService> {
    static INSTANCE: OnceLock<Arc<vibex_archive_viewer::ArchiveService>> = OnceLock::new();
    Arc::clone(INSTANCE.get_or_init(|| Arc::new(vibex_archive_viewer::ArchiveService::default())))
}

impl ArchiveDriver {
    async fn open_session(
        &self,
        req: OpenArchiveSessionRequest,
    ) -> Result<ArchiveDocumentSnapshot, BackendError> {
        match self {
            Self::Backend(facade) => facade.archive().open_archive_session(req).await,
            Self::Standalone(svc) => svc
                .open_session_async(req)
                .await
                .map_err(BackendError::from),
        }
    }

    async fn read_entry(
        &self,
        req: ReadArchiveEntryRequest,
    ) -> Result<ArchiveEntryPreview, BackendError> {
        match self {
            Self::Backend(facade) => facade.archive().read_archive_entry(req).await,
            Self::Standalone(svc) => svc.read_entry_async(req).await.map_err(BackendError::from),
        }
    }

    async fn extract(
        &self,
        req: ExtractArchiveRequest,
    ) -> Result<ExtractArchiveResult, BackendError> {
        match self {
            Self::Backend(facade) => facade.archive().extract_archive(req).await,
            Self::Standalone(svc) => svc.extract_async(req).await.map_err(BackendError::from),
        }
    }

    async fn close_session(&self, session_id: ArchiveSessionId) {
        match self {
            Self::Backend(facade) => {
                let _ = facade.archive().close_archive_session(session_id).await;
            }
            Self::Standalone(svc) => {
                svc.close_session_async(session_id).await;
            }
        }
    }
}

struct ArchiveNshHostState {
    nsh_view: Entity<nsh_platform_gpui::AppView>,
    bridge: Arc<ArchiveBridge>,
    env: NshHostEnv,
    _command_task: Task<()>,
}

pub struct ArchiveSurface {
    driver: ArchiveDriver,
    workspace_id: Option<WorkspaceId>,
    relative_path: String,
    local_path: Option<PathBuf>,
    display_title: String,
    phase: ArchiveContentPhase,
    sidebar_open: bool,
    busy: bool,
    extracting: bool,
    notice: Option<String>,
    zoom_percent: u16,
    filter_query: String,
    active_session_id: Option<ArchiveSessionId>,
    document: Option<PtrEqArc<ArchiveDocumentSnapshot>>,
    selected_entry_path: Option<String>,
    entry_loading: bool,
    entry_error: Option<String>,
    entry_preview: Option<PtrEqArc<ArchiveEntryPreview>>,
    snapshot_dirty: bool,
    nsh_host: Option<ArchiveNshHostState>,
    _active_task: Option<Task<()>>,
}

impl ArchiveSurface {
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
            driver: ArchiveDriver::Backend(Arc::new(backend)),
            workspace_id,
            relative_path,
            local_path,
            display_title: title,
            phase: ArchiveContentPhase::Loading,
            sidebar_open: true,
            busy: true,
            extracting: false,
            notice: None,
            zoom_percent: 100,
            filter_query: String::new(),
            active_session_id: None,
            document: None,
            selected_entry_path: None,
            entry_loading: false,
            entry_error: None,
            entry_preview: None,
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
            driver: ArchiveDriver::Standalone(shared_standalone_archive_service()),
            workspace_id: None,
            relative_path: path_str,
            local_path: Some(local_path),
            display_title: title,
            phase: ArchiveContentPhase::Loading,
            sidebar_open: true,
            busy: true,
            extracting: false,
            notice: None,
            zoom_percent: 100,
            filter_query: String::new(),
            active_session_id: None,
            document: None,
            selected_entry_path: None,
            entry_loading: false,
            entry_error: None,
            entry_preview: None,
            snapshot_dirty: true,
            nsh_host: None,
            _active_task: None,
        };
        this.open_document(cx);
        this
    }

    pub fn release_resources(&mut self, cx: &mut Context<Self>) {
        self._active_task = None;
        if let Some(session_id) = self.active_session_id.take() {
            let driver = self.driver.clone();
            gpui_tokio::Tokio::spawn(cx, async move {
                driver.close_session(session_id).await;
            })
            .detach();
        }
        if let Some(host) = self.nsh_host.take() {
            host.nsh_view.read(cx).stop();
        }
    }

    fn open_document(&mut self, cx: &mut Context<Self>) {
        self.phase = ArchiveContentPhase::Loading;
        self.busy = true;
        self.notice = None;
        self.entry_error = None;
        self.entry_preview = None;
        self.selected_entry_path = None;
        self.snapshot_dirty = true;
        cx.notify();

        let previous_session = self.active_session_id.take();
        let driver = self.driver.clone();
        let req = OpenArchiveSessionRequest {
            workspace_id: self.workspace_id.clone(),
            path: self.relative_path.clone(),
        };

        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            if let Some(prev) = previous_session {
                driver.close_session(prev).await;
            }
            driver.open_session(req).await
        });

        self._active_task = Some(cx.spawn(async move |entity: WeakEntity<Self>, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                this.busy = false;
                match outcome {
                    Ok(Ok(doc)) => {
                        let first_file = doc
                            .entries
                            .iter()
                            .find(|e| e.kind == ArchiveEntryKind::File && !e.is_encrypted)
                            .map(|e| e.path.clone());
                        this.active_session_id = Some(doc.session_id.clone());
                        this.display_title = doc.title.clone();
                        this.document = Some(PtrEqArc::new(doc));
                        this.phase = ArchiveContentPhase::Ready;
                        this.snapshot_dirty = true;
                        cx.notify();
                        if let Some(entry_path) = first_file {
                            this.select_entry(entry_path, cx);
                        }
                    }
                    Ok(Err(err)) => {
                        this.phase = ArchiveContentPhase::Error {
                            code: err.code,
                            message: err.message,
                        };
                        this.snapshot_dirty = true;
                        cx.notify();
                    }
                    Err(err) => {
                        this.phase = ArchiveContentPhase::Error {
                            code: "archive_task_join".to_string(),
                            message: err.to_string(),
                        };
                        this.snapshot_dirty = true;
                        cx.notify();
                    }
                }
            });
        }));
    }

    fn select_entry(&mut self, entry_path: String, cx: &mut Context<Self>) {
        let Some(session_id) = self.active_session_id.clone() else {
            return;
        };
        self.selected_entry_path = Some(entry_path.clone());
        self.entry_loading = true;
        self.entry_error = None;
        self.snapshot_dirty = true;
        cx.notify();

        let driver = self.driver.clone();
        let req = ReadArchiveEntryRequest {
            session_id,
            entry_path: entry_path.clone(),
            max_bytes: None,
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move { driver.read_entry(req).await });
        self._active_task = Some(cx.spawn(async move |entity: WeakEntity<Self>, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                if this.selected_entry_path.as_deref() != Some(entry_path.as_str()) {
                    return;
                }
                this.entry_loading = false;
                match outcome {
                    Ok(Ok(preview)) => {
                        this.entry_preview = Some(PtrEqArc::new(preview));
                        this.entry_error = None;
                    }
                    Ok(Err(err)) => {
                        this.entry_preview = None;
                        this.entry_error = Some(err.message);
                    }
                    Err(err) => {
                        this.entry_preview = None;
                        this.entry_error = Some(err.to_string());
                    }
                }
                this.snapshot_dirty = true;
                cx.notify();
            });
        }));
    }

    fn extract_entries(&mut self, entry_paths: Vec<String>, cx: &mut Context<Self>) {
        let Some(session_id) = self.active_session_id.clone() else {
            return;
        };
        if self.extracting {
            return;
        }
        self.extracting = true;
        self.notice = None;
        self.snapshot_dirty = true;
        cx.notify();

        let driver = self.driver.clone();
        let req = ExtractArchiveRequest {
            session_id,
            target_subdir: None,
            entry_paths,
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move { driver.extract(req).await });
        self._active_task = Some(cx.spawn(async move |entity: WeakEntity<Self>, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                this.extracting = false;
                match outcome {
                    Ok(Ok(res)) => {
                        let summary = locale::text(
                            "Extracted {files} files ({size}) to {dir}",
                            "已解压 {files} 个文件（{size}）到 {dir}",
                            "已解壓 {files} 個檔案（{size}）至 {dir}",
                        )
                        .replace("{files}", &res.extracted_files.to_string())
                        .replace("{size}", &format_human_bytes(res.extracted_bytes))
                        .replace("{dir}", &res.destination_dir);
                        this.notice = Some(summary);
                        cx.emit(ArchiveSurfaceEvent::Extracted {
                            destination_dir: res.destination_dir,
                        });
                    }
                    Ok(Err(err)) => {
                        this.notice = Some(err.message);
                    }
                    Err(err) => {
                        this.notice = Some(err.to_string());
                    }
                }
                this.snapshot_dirty = true;
                cx.notify();
            });
        }));
    }

    fn handle_command(&mut self, cmd: ArchiveUiCommand, cx: &mut Context<Self>) {
        match cmd {
            ArchiveUiCommand::ToggleSidebar => {
                self.sidebar_open = !self.sidebar_open;
                self.snapshot_dirty = true;
                cx.notify();
            }
            ArchiveUiCommand::SetFilter(query) => {
                self.filter_query = query;
                self.snapshot_dirty = true;
                cx.notify();
            }
            ArchiveUiCommand::SelectEntry(path) => {
                self.select_entry(path, cx);
            }
            ArchiveUiCommand::ExtractAll => {
                self.extract_entries(Vec::new(), cx);
            }
            ArchiveUiCommand::ExtractSelected => {
                if let Some(path) = self.selected_entry_path.clone() {
                    self.extract_entries(vec![path], cx);
                }
            }
            ArchiveUiCommand::QuoteSelection => {
                let snap = self.build_snapshot(0, cx);
                if let Some(anchor) = snap.format_quote_anchor() {
                    cx.emit(ArchiveSurfaceEvent::QuoteToChat { text: anchor });
                }
            }
            ArchiveUiCommand::SetZoom(zoom) => {
                self.zoom_percent = clamp_archive_zoom(zoom);
                self.snapshot_dirty = true;
                cx.notify();
            }
            ArchiveUiCommand::OpenInSystemApp => {
                let target = self
                    .local_path
                    .as_ref()
                    .map(|p| p.to_string_lossy().to_string())
                    .unwrap_or_else(|| self.relative_path.clone());
                cx.emit(ArchiveSurfaceEvent::OpenInSystemApp { path: target });
            }
            ArchiveUiCommand::Reload => {
                self.open_document(cx);
            }
            ArchiveUiCommand::DismissNotice => {
                self.notice = None;
                self.snapshot_dirty = true;
                cx.notify();
            }
        }
    }

    fn build_snapshot(&self, revision: u64, cx: &Context<Self>) -> Arc<ArchiveUiSnapshot> {
        let reduced_motion = crate::motion::reduced_motion(cx);
        let palette = build_nsh_theme_palette(cx);
        Arc::new(ArchiveUiSnapshot {
            revision,
            locale: current_nsh_locale(),
            dark_mode: palette.dark,
            theme_palette: Some(palette),
            appearance: current_nsh_appearance(reduced_motion, cx),
            compact_mode: false,
            phase: self.phase.clone(),
            sidebar_open: self.sidebar_open,
            display_title: self.display_title.clone(),
            relative_path: Some(self.relative_path.clone()),
            system_open_available: self.local_path.is_some(),
            busy: self.busy,
            extracting: self.extracting,
            notice: self.notice.clone(),
            zoom_percent: self.zoom_percent,
            filter_query: self.filter_query.clone(),
            document: self.document.clone(),
            selected_entry_path: self.selected_entry_path.clone(),
            entry_loading: self.entry_loading,
            entry_error: self.entry_error.clone(),
            entry_preview: self.entry_preview.clone(),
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
            let initial = self.build_snapshot(1, cx);
            let (bridge, mut cmd_rx) = ArchiveBridge::new(initial);
            let (nsh_view, env) = mount_nsh_view::<ArchiveWorkbenchRoot, ArchiveBridge, Self>(
                "vibex-archive-workbench",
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
            self.nsh_host = Some(ArchiveNshHostState {
                nsh_view,
                bridge,
                env,
                _command_task: command_task,
            });
            self.snapshot_dirty = false;
        }
    }
}

impl Render for ArchiveSurface {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_nsh_host(window, cx);
        let reduced_motion = crate::motion::reduced_motion(cx);
        let next_rev = if let Some(host) = self.nsh_host.as_mut() {
            host.bridge.set_reduced_motion(reduced_motion);
            let env_changed = host.env.sync(&host.nsh_view, reduced_motion, cx);
            if self.snapshot_dirty || env_changed {
                Some(host.env.next_revision())
            } else {
                None
            }
        } else {
            None
        };
        if let Some(rev) = next_rev {
            let snapshot = self.build_snapshot(rev, cx);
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
