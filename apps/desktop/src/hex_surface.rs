//! Desktop Native Shell (`nsh`) Spatial Hex Binary Inspector host (`apps/desktop/src/hex_surface.rs`).
//!
//! Mounts [`vibex_inspect_ui::HexWorkbenchRoot`] inside `apps/desktop` via
//! `nsh_platform_gpui::AppView`, fetching bounded (`<= 64 KiB`) slices off-thread
//! from [`BackendFacade::file`] (workspace & remote files) or directly from disk
//! via [`vibex_fs::read_local_hex_slice`] (external local files).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::Engine as _;
use futures_util::StreamExt as _;
use gpui::{
    Context, Entity, EventEmitter, IntoElement, ParentElement as _, Render, Styled as _, Task,
    WeakEntity, Window, div,
};
use vibex_backend::{BackendError, BackendFacade};
use vibex_core::{
    FILE_HEX_DEFAULT_PAGE_BYTES, FileHexSliceRequest, FileHexSliceResponse, WorkspaceId,
};
use vibex_inspect_ui::{
    HEX_DEFAULT_SELECTION_LEN, HexBridge, HexContentPhase, HexUiCommand, HexUiSnapshot,
    HexWorkbenchRoot, PtrEqArc, clamp_inspect_zoom, parse_hex_or_dec_offset,
};

use crate::locale;
use crate::nsh_host::{NshHostEnv, build_nsh_theme_palette, current_nsh_locale, mount_nsh_view};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HexSurfaceEvent {
    QuoteToChat { text: String },
    OpenInSystemApp { path: String },
}

impl EventEmitter<HexSurfaceEvent> for HexSurface {}

#[derive(Clone)]
enum HexDriver {
    Backend(Arc<BackendFacade>),
    LocalExternal(PathBuf),
}

impl HexDriver {
    async fn read_slice(
        &self,
        workspace_id: Option<WorkspaceId>,
        relative_path: String,
        offset: u64,
        length: usize,
    ) -> Result<FileHexSliceResponse, BackendError> {
        match self {
            Self::Backend(facade) => {
                let ws = workspace_id.ok_or_else(|| {
                    BackendError::unsupported(
                        "workspace_not_selected",
                        locale::text(
                            "Select a workspace before inspecting binary files",
                            "检查二进制文件前请先选择工作区",
                            "檢查二進位檔案前請先選擇工作區",
                        ),
                    )
                })?;
                facade
                    .file()
                    .read_file_hex_slice(FileHexSliceRequest {
                        workspace_id: ws,
                        path: relative_path,
                        offset,
                        length,
                    })
                    .await
            }
            Self::LocalExternal(abs_path) => {
                let path = abs_path.clone();
                let display = relative_path.clone();
                tokio::task::spawn_blocking(move || {
                    vibex_fs::read_local_hex_slice(
                        &path,
                        WorkspaceId::default(),
                        &display,
                        offset,
                        length,
                    )
                })
                .await
                .map_err(|err| BackendError::failed("hex_read_join_error", err.to_string()))?
                .map_err(BackendError::from)
            }
        }
    }
}

struct HexNshHostState {
    nsh_view: Entity<nsh_platform_gpui::AppView>,
    bridge: Arc<HexBridge>,
    env: NshHostEnv,
    _command_task: Task<()>,
}

pub struct HexSurface {
    driver: HexDriver,
    workspace_id: Option<WorkspaceId>,
    relative_path: String,
    local_path: Option<PathBuf>,
    display_title: String,
    phase: HexContentPhase,
    total_size: u64,
    offset: u64,
    bytes: PtrEqArc<Vec<u8>>,
    eof: bool,
    magic_label: String,
    page_size: usize,
    selected_rel: usize,
    selection_len: usize,
    inspector_open: bool,
    zoom_percent: u16,
    notice: Option<String>,
    snapshot_dirty: bool,
    nsh_host: Option<HexNshHostState>,
    _active_task: Option<Task<()>>,
}

impl HexSurface {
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
            driver: HexDriver::Backend(Arc::new(backend)),
            workspace_id,
            relative_path,
            local_path,
            display_title: title,
            phase: HexContentPhase::Loading,
            total_size: 0,
            offset: 0,
            bytes: PtrEqArc::new(Vec::new()),
            eof: false,
            magic_label: String::new(),
            page_size: FILE_HEX_DEFAULT_PAGE_BYTES,
            selected_rel: 0,
            selection_len: HEX_DEFAULT_SELECTION_LEN,
            inspector_open: true,
            zoom_percent: 100,
            notice: None,
            snapshot_dirty: true,
            nsh_host: None,
            _active_task: None,
        };
        this.load_slice(0, 0, cx);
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
            driver: HexDriver::LocalExternal(local_path.clone()),
            workspace_id: None,
            relative_path: path_str,
            local_path: Some(local_path),
            display_title: title,
            phase: HexContentPhase::Loading,
            total_size: 0,
            offset: 0,
            bytes: PtrEqArc::new(Vec::new()),
            eof: false,
            magic_label: String::new(),
            page_size: FILE_HEX_DEFAULT_PAGE_BYTES,
            selected_rel: 0,
            selection_len: HEX_DEFAULT_SELECTION_LEN,
            inspector_open: true,
            zoom_percent: 100,
            notice: None,
            snapshot_dirty: true,
            nsh_host: None,
            _active_task: None,
        };
        this.load_slice(0, 0, cx);
        this
    }

    pub fn release_resources(&mut self, cx: &mut Context<Self>) {
        self._active_task = None;
        if let Some(host) = self.nsh_host.take() {
            host.nsh_view.read(cx).stop();
        }
    }

    fn load_slice(&mut self, offset: u64, select_rel: usize, cx: &mut Context<Self>) {
        self.phase = HexContentPhase::Loading;
        self.notice = None;
        self.snapshot_dirty = true;
        cx.notify();

        let driver = self.driver.clone();
        let ws = self.workspace_id.clone();
        let rel = self.relative_path.clone();
        let page_size = self.page_size;

        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            driver.read_slice(ws, rel, offset, page_size).await
        });

        self._active_task = Some(cx.spawn(async move |entity: WeakEntity<Self>, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                match outcome {
                    Ok(Ok(slice)) => {
                        match base64::engine::general_purpose::STANDARD.decode(&slice.bytes_base64)
                        {
                            Ok(decoded) => {
                                this.total_size = slice.total_size;
                                this.offset = slice.offset;
                                this.eof = slice.eof;
                                this.magic_label = slice.magic_label;
                                this.selected_rel = select_rel.min(decoded.len().saturating_sub(1));
                                this.bytes = PtrEqArc::new(decoded);
                                this.phase = HexContentPhase::Ready;
                            }
                            Err(err) => {
                                this.phase = HexContentPhase::Error(locale::text_filled(
                                    "Failed to decode binary slice: {error}",
                                    "解码二进制切片失败：{error}",
                                    "解碼二進位切片失敗：{error}",
                                    &[("error", err.to_string())],
                                ));
                            }
                        }
                    }
                    Ok(Err(err)) => {
                        this.phase = HexContentPhase::Error(err.message);
                    }
                    Err(_) => {
                        this.phase = HexContentPhase::Error(
                            locale::text(
                                "Hex inspection task stopped unexpectedly",
                                "十六进制检查任务意外中断",
                                "十六進位檢查任務意外中斷",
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

    fn handle_command(&mut self, cmd: HexUiCommand, cx: &mut Context<Self>) {
        let page = self.page_size as u64;
        match cmd {
            HexUiCommand::FirstPage => self.load_slice(0, 0, cx),
            HexUiCommand::PrevPage => {
                let target = self.offset.saturating_sub(page);
                self.load_slice(target, 0, cx);
            }
            HexUiCommand::NextPage => {
                let next = self.offset.saturating_add(page);
                if next < self.total_size {
                    self.load_slice(next, 0, cx);
                }
            }
            HexUiCommand::LastPage => {
                if self.total_size > 0 {
                    let last_page_start = (self.total_size.saturating_sub(1) / page) * page;
                    self.load_slice(last_page_start, 0, cx);
                }
            }
            HexUiCommand::JumpToOffset(raw) => {
                if let Some(target) = parse_hex_or_dec_offset(&raw) {
                    let clamped = target.min(self.total_size.saturating_sub(1));
                    let aligned_page = (clamped / page) * page;
                    let rel = usize::try_from(clamped.saturating_sub(aligned_page)).unwrap_or(0);
                    if aligned_page == self.offset && matches!(self.phase, HexContentPhase::Ready) {
                        self.selected_rel = rel.min(self.bytes.len().saturating_sub(1));
                        self.snapshot_dirty = true;
                        cx.notify();
                    } else {
                        self.load_slice(aligned_page, rel, cx);
                    }
                } else {
                    self.notice = Some(
                        locale::text(
                            "Enter a hex (0x1A0) or decimal offset",
                            "请输入十六进制 (0x1A0) 或十进制偏移",
                            "請輸入十六進位 (0x1A0) 或十進位偏移",
                        )
                        .to_string(),
                    );
                    self.snapshot_dirty = true;
                    cx.notify();
                }
            }
            HexUiCommand::SelectByte(rel) => {
                self.selected_rel = rel.min(self.bytes.len().saturating_sub(1));
                self.snapshot_dirty = true;
                cx.notify();
            }
            HexUiCommand::StepByte(delta) => {
                let next = if delta < 0 {
                    self.selected_rel
                        .saturating_sub(delta.unsigned_abs() as usize)
                } else {
                    self.selected_rel
                        .saturating_add(delta as usize)
                        .min(self.bytes.len().saturating_sub(1))
                };
                self.selected_rel = next;
                self.snapshot_dirty = true;
                cx.notify();
            }
            HexUiCommand::ToggleInspector => {
                self.inspector_open = !self.inspector_open;
                self.snapshot_dirty = true;
                cx.notify();
            }
            HexUiCommand::SetZoom(zoom) => {
                self.zoom_percent = clamp_inspect_zoom(zoom);
                self.snapshot_dirty = true;
                cx.notify();
            }
            HexUiCommand::ResetZoom => {
                self.zoom_percent = 100;
                self.snapshot_dirty = true;
                cx.notify();
            }
            HexUiCommand::QuoteSelection => {
                let snap = self.build_snapshot(cx);
                let anchor = snap.active_anchor();
                cx.emit(HexSurfaceEvent::QuoteToChat { text: anchor });
                self.notice = Some(
                    locale::text(
                        "Quoted slice to chat",
                        "已引用切片到对话",
                        "已引用切片到對話",
                    )
                    .to_string(),
                );
                self.snapshot_dirty = true;
                cx.notify();
            }
            HexUiCommand::OpenInSystemApp => {
                let target = self
                    .local_path
                    .as_ref()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_else(|| self.relative_path.clone());
                cx.emit(HexSurfaceEvent::OpenInSystemApp { path: target });
            }
            HexUiCommand::DismissNotice => {
                self.notice = None;
                self.snapshot_dirty = true;
                cx.notify();
            }
            HexUiCommand::Retry => {
                self.load_slice(self.offset, self.selected_rel, cx);
            }
        }
    }

    fn build_snapshot(&self, cx: &Context<Self>) -> Arc<HexUiSnapshot> {
        let palette = build_nsh_theme_palette(cx);
        Arc::new(HexUiSnapshot {
            display_title: self.display_title.clone(),
            file_path: self.relative_path.clone(),
            dark_mode: palette.dark,
            theme_palette: Some(palette),
            locale: current_nsh_locale(),
            compact_mode: false,
            phase: self.phase.clone(),
            total_size: self.total_size,
            offset: self.offset,
            bytes: self.bytes.clone(),
            eof: self.eof,
            magic_label: self.magic_label.clone(),
            page_size: self.page_size,
            selected_rel: self.selected_rel,
            selection_len: self.selection_len,
            inspector_open: self.inspector_open,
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
            let (bridge, mut cmd_rx) = HexBridge::new(initial);
            let (nsh_view, env) = mount_nsh_view::<HexWorkbenchRoot, HexBridge, Self>(
                "vibex-hex-workbench",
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
            self.nsh_host = Some(HexNshHostState {
                nsh_view,
                bridge,
                env,
                _command_task: command_task,
            });
            self.snapshot_dirty = false;
        }
    }
}

impl Render for HexSurface {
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
