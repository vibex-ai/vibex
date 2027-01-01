//! Desktop Native Shell (`nsh`) Spatial Media Surface host (`apps/desktop/src/media_surface.rs`).
//!
//! Mounts [`vibex_media_ui::MediaWorkbenchRoot`] inside `apps/desktop` with the
//! registered Route B [`crate::media_player::register_desktop_media_component`]
//! (`"vibex-media-video"`), backed by [`BackendFacade::media`] (workspace &
//! remote files via local HTTP 206 / `RemoteMediaLoopbackProxy`) or a standalone
//! local [`vibex_media_engine::MediaService`] (external local files).

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use futures_util::StreamExt as _;
use gpui::{
    Context, Entity, EventEmitter, IntoElement, ParentElement as _, Render, Styled as _, Task,
    WeakEntity, Window, div,
};
use vibex_backend::{BackendError, BackendFacade};
use vibex_core::{MediaDocumentSnapshot, MediaSessionId, OpenMediaSessionRequest, WorkspaceId};
use vibex_media_ui::{
    MediaBridge, MediaContentPhase, MediaHostKind, MediaTimestampNote, MediaUiCommand,
    MediaUiSnapshot, MediaWorkbenchRoot, PtrEqArc,
};
use vibex_remote_client::RemoteMediaLoopbackProxy;

use crate::locale;
use crate::nsh_host::{
    NshHostEnv, build_nsh_theme_palette, current_nsh_appearance, current_nsh_locale,
    mount_nsh_view_with_components,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaSurfaceEvent {
    QuoteToChat { text: String },
    OpenInSystemApp { path: String },
}

impl EventEmitter<MediaSurfaceEvent> for MediaSurface {}

#[derive(Clone)]
enum MediaDriver {
    Backend(Arc<BackendFacade>),
    Standalone(Arc<vibex_media_engine::MediaService>),
}

fn shared_standalone_media_service() -> Arc<vibex_media_engine::MediaService> {
    static INSTANCE: OnceLock<Arc<vibex_media_engine::MediaService>> = OnceLock::new();
    Arc::clone(INSTANCE.get_or_init(|| Arc::new(vibex_media_engine::MediaService::default())))
}

impl MediaDriver {
    async fn open_session(
        &self,
        req: OpenMediaSessionRequest,
    ) -> Result<MediaDocumentSnapshot, BackendError> {
        match self {
            Self::Backend(facade) => facade.media().open_media_session(req).await,
            Self::Standalone(svc) => svc
                .open_session_async(req)
                .await
                .map_err(BackendError::from),
        }
    }

    async fn close_session(&self, session_id: MediaSessionId) {
        match self {
            Self::Backend(facade) => {
                let _ = facade.media().close_media_session(session_id).await;
            }
            Self::Standalone(svc) => {
                svc.close_session_async(session_id).await;
            }
        }
    }
}

struct MediaNshHostState {
    nsh_view: Entity<nsh_platform_gpui::AppView>,
    bridge: Arc<MediaBridge>,
    env: NshHostEnv,
    _command_task: Task<()>,
}

pub struct MediaSurface {
    driver: MediaDriver,
    workspace_id: Option<WorkspaceId>,
    relative_path: String,
    local_path: Option<PathBuf>,
    display_title: String,
    phase: MediaContentPhase,
    notice: Option<String>,
    active_session_id: Option<MediaSessionId>,
    document: Option<PtrEqArc<MediaDocumentSnapshot>>,
    playback_url: Option<String>,
    remote_proxy: Option<RemoteMediaLoopbackProxy>,
    notes_open: bool,
    notes: Vec<MediaTimestampNote>,
    next_note_id: u64,
    snapshot_dirty: bool,
    nsh_host: Option<MediaNshHostState>,
    _active_task: Option<Task<()>>,
}

impl MediaSurface {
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
            driver: MediaDriver::Backend(Arc::new(backend)),
            workspace_id,
            relative_path,
            local_path,
            display_title: title,
            phase: MediaContentPhase::Loading,
            notice: None,
            active_session_id: None,
            document: None,
            playback_url: None,
            remote_proxy: None,
            notes_open: false,
            notes: Vec::new(),
            next_note_id: 1,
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
            driver: MediaDriver::Standalone(shared_standalone_media_service()),
            workspace_id: None,
            relative_path: path_str,
            local_path: Some(local_path),
            display_title: title,
            phase: MediaContentPhase::Loading,
            notice: None,
            active_session_id: None,
            document: None,
            playback_url: None,
            remote_proxy: None,
            notes_open: false,
            notes: Vec::new(),
            next_note_id: 1,
            snapshot_dirty: true,
            nsh_host: None,
            _active_task: None,
        };
        this.open_document(cx);
        this
    }

    pub fn release_resources(&mut self, cx: &mut Context<Self>) {
        self._active_task = None;
        self.remote_proxy = None;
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
        self.phase = MediaContentPhase::Loading;
        self.notice = None;
        self.playback_url = None;
        self.remote_proxy = None;
        self.snapshot_dirty = true;
        cx.notify();

        let previous_session = self.active_session_id.take();
        let driver = self.driver.clone();
        let local_path = self.local_path.clone();
        let req = OpenMediaSessionRequest {
            workspace_id: self.workspace_id.clone(),
            path: self.relative_path.clone(),
        };

        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            if let Some(prev) = previous_session {
                driver.close_session(prev).await;
            }
            let doc = driver.open_session(req).await?;

            // Local desktop files play via loopback HTTP 206 (or direct file:// URI);
            // remote workspaces stream via an ephemeral 127.0.0.1 HTTP 206 proxy
            // backed by `MediaBackend::read_media_range` so LAN/TLS/Relay all scrub cleanly.
            let mut proxy: Option<RemoteMediaLoopbackProxy> = None;
            let playback_url = if let Some(ref lp) = local_path {
                url::Url::from_file_path(lp)
                    .ok()
                    .filter(|_| lp.is_file())
                    .map(|u| u.to_string())
                    .or_else(|| doc.local_stream_url.clone())
            } else if let MediaDriver::Backend(ref facade) = driver {
                let p = RemoteMediaLoopbackProxy::start(
                    Arc::clone(facade.media()),
                    doc.session_id.clone(),
                    doc.stream_token.clone(),
                    &doc.title,
                    doc.mime_type.clone(),
                    doc.file_size_bytes,
                )
                .await
                .map_err(|err| BackendError::failed("media_proxy_bind_failed", err.to_string()))?;
                let u = p.url().to_string();
                proxy = Some(p);
                Some(u)
            } else {
                doc.local_stream_url.clone()
            };

            Ok::<_, BackendError>((doc, playback_url, proxy))
        });

        self._active_task = Some(cx.spawn(async move |entity: WeakEntity<Self>, cx| {
            let outcome = runner.await;
            let _ = entity.update(cx, |this, cx| {
                match outcome {
                    Ok(Ok((doc, url, proxy))) => {
                        this.active_session_id = Some(doc.session_id.clone());
                        this.display_title = doc.title.clone();
                        this.document = Some(PtrEqArc::new(doc));
                        this.playback_url = url;
                        this.remote_proxy = proxy;
                        this.phase = MediaContentPhase::Ready;
                    }
                    Ok(Err(err)) => {
                        this.phase = MediaContentPhase::Error {
                            code: err.code,
                            message: err.message,
                        };
                    }
                    Err(err) => {
                        this.phase = MediaContentPhase::Error {
                            code: "media_task_join".to_string(),
                            message: err.to_string(),
                        };
                    }
                }
                this.snapshot_dirty = true;
                cx.notify();
            });
        }));
    }

    fn handle_command(&mut self, cmd: MediaUiCommand, cx: &mut Context<Self>) {
        match cmd {
            MediaUiCommand::QuoteTimestamp {
                start_secs,
                end_secs,
            } => {
                let snap = self.build_snapshot(0, cx);
                if let Some(anchor) = snap.format_quote_at(start_secs, end_secs) {
                    cx.emit(MediaSurfaceEvent::QuoteToChat { text: anchor });
                }
            }
            MediaUiCommand::DispatchNotesToChat => {
                let snap = self.build_snapshot(0, cx);
                if let Some(md) = snap.format_notes_for_chat() {
                    cx.emit(MediaSurfaceEvent::QuoteToChat { text: md });
                    self.notice = Some(
                        locale::text(
                            "Dispatched notes to chat",
                            "已将时间点批注发送到对话",
                            "已將時間點批註傳送到對話",
                        )
                        .to_string(),
                    );
                    self.snapshot_dirty = true;
                    cx.notify();
                }
            }
            MediaUiCommand::ToggleNotes => {
                self.notes_open = !self.notes_open;
                self.snapshot_dirty = true;
                cx.notify();
            }
            MediaUiCommand::AddNote { start_secs, text } => {
                let id = self.next_note_id;
                self.next_note_id = self.next_note_id.saturating_add(1);
                self.notes.push(MediaTimestampNote {
                    id,
                    start_secs: start_secs.max(0.0),
                    end_secs: None,
                    text,
                });
                self.notes.sort_by(|a, b| {
                    a.start_secs
                        .partial_cmp(&b.start_secs)
                        .unwrap_or(std::cmp::Ordering::Equal)
                });
                self.notes_open = true;
                self.snapshot_dirty = true;
                cx.notify();
            }
            MediaUiCommand::RemoveNote { id } => {
                self.notes.retain(|n| n.id != id);
                self.snapshot_dirty = true;
                cx.notify();
            }
            MediaUiCommand::OpenInSystemApp => {
                let target = self
                    .local_path
                    .as_ref()
                    .map(|p| p.to_string_lossy().to_string())
                    .unwrap_or_else(|| self.relative_path.clone());
                cx.emit(MediaSurfaceEvent::OpenInSystemApp { path: target });
            }
            MediaUiCommand::Reload => {
                self.open_document(cx);
            }
            MediaUiCommand::DismissNotice => {
                self.notice = None;
                self.snapshot_dirty = true;
                cx.notify();
            }
        }
    }

    fn build_snapshot(&self, revision: u64, cx: &Context<Self>) -> Arc<MediaUiSnapshot> {
        let reduced_motion = crate::motion::reduced_motion(cx);
        let palette = build_nsh_theme_palette(cx);
        Arc::new(MediaUiSnapshot {
            revision,
            locale: current_nsh_locale(),
            dark_mode: palette.dark,
            theme_palette: Some(palette),
            appearance: current_nsh_appearance(reduced_motion, cx),
            compact_mode: false,
            host_kind: MediaHostKind::DesktopNative,
            phase: self.phase.clone(),
            display_title: self.display_title.clone(),
            relative_path: Some(self.relative_path.clone()),
            system_open_available: self.local_path.is_some(),
            notice: self.notice.clone(),
            document: self.document.clone(),
            playback_url: self.playback_url.clone(),
            notes_open: self.notes_open,
            notes: self.notes.clone(),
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
            let (bridge, mut cmd_rx) = MediaBridge::new(initial);
            let (nsh_view, env) =
                mount_nsh_view_with_components::<MediaWorkbenchRoot, MediaBridge, Self>(
                    "vibex-media-workbench",
                    Arc::clone(&bridge),
                    reduced_motion,
                    false,
                    crate::media_player::register_desktop_media_component,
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
            self.nsh_host = Some(MediaNshHostState {
                nsh_view,
                bridge,
                env,
                _command_task: command_task,
            });
            self.snapshot_dirty = false;
        }
    }
}

impl Render for MediaSurface {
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
