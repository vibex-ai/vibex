//! Authority-agnostic browser transport for the desktop browser panel.
//!
//! The panel paints encoded screencast frames and forwards input, but never
//! owns the browser process or the CDP connection. In native mode those come
//! from the in-process runtime; with a paired runtime the same contract is
//! served through [`BrowserBackend`] over Remote v2 (RPC + binary screencast
//! frame stream). When connected to an older remote runtime that does not
//! advertise `browser_frames`, the transport degrades cleanly with an explicit
//! reason instead of spinning.

use std::{
    future::Future,
    pin::Pin,
    sync::Arc,
    task::{Context as TaskContext, Poll},
};

use tokio::runtime::Handle;
use vibex_backend::{
    BackendError, BrowserBackend, BrowserDialogResolution,
    BrowserFrameSubscription as BackendBrowserFrameSubscription, BrowserInputPayload,
    BrowserInputRequest, BrowserSessionOpenRequest, BrowserTabOpenRequest, BrowserTabSelection,
    BrowserViewportRequest, MutationRequest,
};
use vibex_browser::{
    BrowserFrameSubscription, BrowserInput, BrowserSelectMenu, BrowserService, BrowserServiceEvent,
    BrowserSessionKey,
};
use vibex_core::{
    BrowserActionRecord, BrowserAvailability, BrowserCaptureQuality, BrowserDataClearReport,
    BrowserElementSource, BrowserFrame, BrowserLoginImportReport, BrowserLoginImportRequest,
    BrowserProfileSource, BrowserSession, BrowserSessionId, BrowserSessionSnapshot, BrowserTab,
    BrowserTabId, BrowserTabOwner, BrowserToolTier, SourceElementMatch, VibexError, VibexSessionId,
    WorkspaceId,
};

/// Failure reported by a [`BrowserTransport`] operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserTransportError {
    pub code: String,
    pub message: String,
}

impl BrowserTransportError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }

    /// True when the failure is "this runtime cannot show a browser", which the
    /// panel renders as a reason rather than as an error.
    pub fn is_unavailable(&self) -> bool {
        self.code.starts_with("browser_unavailable")
            || self.code == "remote_browser_unavailable"
            || self.code == "browser_not_running"
    }
}

impl From<VibexError> for BrowserTransportError {
    fn from(error: VibexError) -> Self {
        Self {
            code: error.code,
            message: error.message,
        }
    }
}

impl From<BackendError> for BrowserTransportError {
    fn from(error: BackendError) -> Self {
        Self {
            code: error.code,
            message: error.message,
        }
    }
}

impl From<vibex_browser::BrowserError> for BrowserTransportError {
    fn from(error: vibex_browser::BrowserError) -> Self {
        Self {
            code: error.code,
            message: error.message,
        }
    }
}

pub type BrowserTransportResult<T> = Result<T, BrowserTransportError>;

pub type BrowserTransportFuture<'a, T> =
    Pin<Box<dyn Future<Output = BrowserTransportResult<T>> + Send + 'a>>;

/// A stream of encoded screencast frames for one tab.
///
/// Frames are latest-value: the transport hands back whatever the runtime most
/// recently encoded, and acknowledging a frame is what releases the browser to
/// encode the next one.
pub enum BrowserFrameStream {
    Local(LocalFrameStream),
    Remote(RemoteFrameStream),
    /// The paired runtime does not advertise live browser frames. Yielding
    /// `None` once lets the panel render the reason instead of spinning.
    Unavailable,
}

pub struct LocalFrameStream {
    subscription: BrowserFrameSubscription,
    /// Acks are sent from a Tokio task, so the stream carries the runtime too:
    /// the pump awaits frames on GPUI's executor. See [`runtime_context`].
    runtime: Handle,
}

pub struct RemoteFrameStream {
    subscription: Box<dyn BackendBrowserFrameSubscription>,
    runtime: Handle,
    dropped_frames: u64,
}

impl BrowserFrameStream {
    /// Waits for the next frame, or `None` when the stream is over.
    pub async fn next(&mut self) -> Option<BrowserFrame> {
        match self {
            Self::Local(stream) => {
                let LocalFrameStream {
                    subscription,
                    runtime,
                } = stream;
                runtime_context(runtime.clone(), subscription.next()).await
            }
            Self::Remote(stream) => {
                let RemoteFrameStream {
                    subscription,
                    runtime,
                    dropped_frames,
                } = stream;
                loop {
                    match runtime_context(runtime.clone(), subscription.next()).await {
                        Ok(Some(batch)) => {
                            *dropped_frames = batch.dropped_frames;
                            if let Some(frame) = batch.frame {
                                return Some(frame);
                            }
                        }
                        Ok(None) | Err(_) => return None,
                    }
                }
            }
            Self::Unavailable => None,
        }
    }

    pub fn dropped_frames(&self) -> u64 {
        match self {
            Self::Local(stream) => stream.subscription.dropped_frames(),
            Self::Remote(stream) => stream.dropped_frames,
            Self::Unavailable => 0,
        }
    }
}

/// Operations the desktop browser panel needs from whichever authority owns the
/// browser.
pub trait BrowserTransport: Send + Sync + 'static {
    /// Upcasts to `Any` so the panel can reach the concrete transport when it
    /// needs an operation the trait does not model (answering a dialog, for
    /// instance, which only the in-process service can do today).
    fn as_any(&self) -> &dyn std::any::Any;

    /// Whether a browser is usable, and if not, why.
    fn availability(&self) -> BrowserTransportFuture<'_, BrowserAvailability>;

    /// Whether the browser renders on this machine.
    ///
    /// A local page is served from this process over `127.0.0.1`, which only a
    /// browser running here can reach. A paired remote runtime keeps its Chrome
    /// on the other host, so those workspaces keep opening pages in the editor
    /// rather than handing the panel an address it could never load.
    fn runs_locally(&self) -> bool {
        false
    }

    /// Whether this transport delivers live browser frames and accepts
    /// interactive toolbar/viewport commands.
    fn supports_live_panel(&self) -> bool {
        true
    }

    fn list_sessions(&self) -> BrowserTransportFuture<'_, Vec<BrowserSession>>;

    fn session_snapshot(
        &self,
        session_id: &BrowserSessionId,
    ) -> BrowserTransportFuture<'_, BrowserSessionSnapshot>;

    /// The session's redacted operation ledger, oldest first.
    ///
    /// The panel shows it so a human can see what the Agent did without having
    /// watched the whole run; the entries carry no page content, form value or
    /// screenshot by construction.
    fn ledger(
        &self,
        session_id: &BrowserSessionId,
    ) -> BrowserTransportFuture<'_, Vec<BrowserActionRecord>>;

    /// Returns the session backing a workspace's panel, creating it if needed.
    fn ensure_workspace_session(
        &self,
        workspace_id: &WorkspaceId,
    ) -> BrowserTransportFuture<'_, BrowserSessionId>;

    fn create_tab(
        &self,
        session_id: &BrowserSessionId,
        url: Option<&str>,
    ) -> BrowserTransportFuture<'_, BrowserTab>;

    fn close_tab(&self, tab_id: &BrowserTabId) -> BrowserTransportFuture<'_, ()>;

    fn select_tab(
        &self,
        session_id: &BrowserSessionId,
        tab_id: &BrowserTabId,
    ) -> BrowserTransportFuture<'_, ()>;

    fn set_viewport(
        &self,
        tab_id: &BrowserTabId,
        width: u32,
        height: u32,
        device_scale_factor: f64,
    ) -> BrowserTransportFuture<'_, ()>;

    fn dispatch_input(
        &self,
        tab_id: &BrowserTabId,
        input: BrowserInput,
    ) -> BrowserTransportFuture<'_, ()>;

    /// Navigates on behalf of the human driving the panel.
    fn navigate(&self, tab_id: &BrowserTabId, url: &str) -> BrowserTransportFuture<'_, ()>;

    fn reload(&self, tab_id: &BrowserTabId, ignore_cache: bool) -> BrowserTransportFuture<'_, ()>;

    /// Moves the tab one entry back in its history.
    fn go_back(&self, tab_id: &BrowserTabId) -> BrowserTransportFuture<'_, ()>;

    /// Moves the tab one entry forward in its history.
    fn go_forward(&self, tab_id: &BrowserTabId) -> BrowserTransportFuture<'_, ()>;

    /// The page's icon, for the preview tab's own icon.
    fn favicon(
        &self,
        tab_id: &BrowserTabId,
    ) -> BrowserTransportFuture<'_, Option<vibex_browser::BrowserFavicon>>;

    /// The page's current selection, for the panel's copy shortcut.
    ///
    /// Headless Chrome's clipboard is its own, so the panel reads the selection
    /// out and writes the system clipboard itself.
    fn selection_text(&self, tab_id: &BrowserTabId) -> BrowserTransportFuture<'_, String>;

    /// A `<select>` under a viewport point, whose popup the panel has to draw.
    fn select_menu_at(
        &self,
        tab_id: &BrowserTabId,
        x: f64,
        y: f64,
    ) -> BrowserTransportFuture<'_, Option<BrowserSelectMenu>>;

    /// Applies an option the human picked from that menu.
    fn choose_select_option(
        &self,
        tab_id: &BrowserTabId,
        index: u32,
        value: &str,
    ) -> BrowserTransportFuture<'_, ()>;

    /// Which source rendered the element at a viewport point.
    ///
    /// The panel's Alt+click asks this so a human can jump from the page to the
    /// code that drew it; a page whose framework cannot answer says so in
    /// `detail` instead of failing.
    fn element_source_at(
        &self,
        tab_id: &BrowserTabId,
        x: f64,
        y: f64,
    ) -> BrowserTransportFuture<'_, BrowserElementSource>;

    /// Allows or denies downloads for the browser behind this transport.
    ///
    /// Denied by default; when allowed the file lands in the runtime's own
    /// download directory under a name the runtime sanitized.
    fn set_downloads_enabled(&self, enabled: bool) -> BrowserTransportFuture<'_, ()>;

    /// Every Chromium-family profile on the runtime host an import can read.
    ///
    /// The profile belongs to the machine running the runtime, which is why a
    /// paired remote runtime cannot answer this from this client's own browser.
    fn browser_profile_sources(&self) -> BrowserTransportFuture<'_, Vec<BrowserProfileSource>>;

    /// Copies one browser profile's login state into the isolated profile.
    ///
    /// The report carries counts only; no cookie or storage value crosses this
    /// seam.
    fn import_browser_login_state(
        &self,
        request: BrowserLoginImportRequest,
    ) -> BrowserTransportFuture<'_, BrowserLoginImportReport>;

    /// Deletes the isolated browser profile and everything in it.
    fn clear_browser_data(&self) -> BrowserTransportFuture<'_, BrowserDataClearReport>;

    /// The page's computed cursor at a viewport point.
    ///
    /// The screencast has no cursor of its own, so the panel asks the page what
    /// a real browser would show there.
    fn cursor_at(
        &self,
        tab_id: &BrowserTabId,
        x: f64,
        y: f64,
    ) -> BrowserTransportFuture<'_, String>;

    /// Searches the page for `query`, returning `(total, current)`.
    ///
    /// `forward` steps to the next match when the query has not changed since
    /// the previous call; that is what Enter and Shift+Enter mean.
    fn find_in_page(
        &self,
        tab_id: &BrowserTabId,
        query: &str,
        forward: bool,
    ) -> BrowserTransportFuture<'_, (u32, u32)>;

    /// Removes the find highlights and the style the search injected.
    fn clear_find_in_page(&self, tab_id: &BrowserTabId) -> BrowserTransportFuture<'_, ()>;

    /// Highlights the element a source line rendered.
    ///
    /// The reverse of [`Self::element_source_at`]: the editor points at code and
    /// the page shows the element. `detail` explains a miss.
    fn highlight_source(
        &self,
        tab_id: &BrowserTabId,
        path: &str,
        line: u32,
    ) -> BrowserTransportFuture<'_, SourceElementMatch>;

    /// Opens the frame stream and turns the screencast on.
    fn subscribe_frames(
        &self,
        tab_id: &BrowserTabId,
        quality: BrowserCaptureQuality,
    ) -> BrowserTransportFuture<'_, BrowserFrameStream>;

    /// Stops the screencast. The target and the page state stay alive.
    fn stop_screencast(&self, tab_id: &BrowserTabId) -> BrowserTransportFuture<'_, ()>;

    /// Answers a blocking JavaScript dialog (`alert`/`confirm`/`prompt`).
    fn resolve_dialog(
        &self,
        _tab_id: &BrowserTabId,
        _accept: bool,
        _prompt_text: Option<&str>,
    ) -> BrowserTransportFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }

    /// Resumes Agent operations on a browser session after human takeover.
    fn resume_agent_operations(
        &self,
        _session_id: &BrowserSessionId,
    ) -> BrowserTransportFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }
}

/// Polls `future` with `handle`'s Tokio runtime context installed.
///
/// The panel drives the transport from GPUI's executor, and the browser service
/// is a Tokio citizen: it spawns the system Chrome, opens async pipes, arms
/// deadlines and calls `tokio::spawn` for frame acks. Polling any of that from a
/// thread with no Tokio context panics inside tokio — the reported failure was
/// `there is no reactor running, must be called from the context of a Tokio 1.x
/// runtime`, raised by tokio's pidfd reaper on the first click of the browser
/// entry.
///
/// Entering the context for the duration of each poll is the fix, rather than
/// spawning the future onto the runtime: a spawned task cannot borrow the
/// transport, and the panel relies on dropping a task to stop waiting for a
/// frame. The guard is dropped before `poll` returns, so it never crosses an
/// await point and the adapter stays `Send` whenever the future is.
fn runtime_context<F: Future>(handle: Handle, future: F) -> RuntimeContext<F> {
    RuntimeContext {
        handle,
        future: Box::pin(future),
    }
}

/// Future adapter built by [`runtime_context`].
struct RuntimeContext<F> {
    handle: Handle,
    /// Boxed so the adapter is `Unpin` without an unsafe projection.
    future: Pin<Box<F>>,
}

impl<F: Future> Future for RuntimeContext<F> {
    type Output = F::Output;

    fn poll(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<Self::Output> {
        // `Pin<Box<F>>` is always `Unpin`, so `get_mut` needs no `unsafe`.
        let this = self.get_mut();
        let _entered = this.handle.enter();
        this.future.as_mut().poll(cx)
    }
}

/// Browser transport backed by the in-process runtime.
pub struct LocalBrowserTransport {
    service: BrowserService,
    /// The runtime the browser service must be polled inside. See
    /// [`runtime_context`].
    runtime: Handle,
}

impl Clone for LocalBrowserTransport {
    fn clone(&self) -> Self {
        Self {
            service: self.service.clone(),
            runtime: self.runtime.clone(),
        }
    }
}

impl LocalBrowserTransport {
    pub fn new(service: BrowserService, runtime: Handle) -> Self {
        Self { service, runtime }
    }

    pub fn service(&self) -> &BrowserService {
        &self.service
    }

    /// Polls a browser-service future inside the runtime.
    ///
    /// Every `BrowserTransport` method already goes through here. Operations the
    /// trait does not model — answering a page dialog is the only one today —
    /// must too, because the GPUI executor has no Tokio reactor.
    pub fn run<'a, T: 'a>(
        &'a self,
        future: impl Future<Output = T> + 'a,
    ) -> impl Future<Output = T> + 'a {
        runtime_context(self.runtime.clone(), future)
    }

    pub fn subscribe_events(&self) -> tokio::sync::broadcast::Receiver<BrowserServiceEvent> {
        self.service.subscribe()
    }
}

impl BrowserTransport for LocalBrowserTransport {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn availability(&self) -> BrowserTransportFuture<'_, BrowserAvailability> {
        let service = self.service.clone();
        Box::pin(self.run(async move { Ok(service.availability().await) }))
    }

    fn runs_locally(&self) -> bool {
        true
    }

    fn list_sessions(&self) -> BrowserTransportFuture<'_, Vec<BrowserSession>> {
        let service = self.service.clone();
        Box::pin(self.run(async move { Ok(service.sessions().await) }))
    }

    fn session_snapshot(
        &self,
        session_id: &BrowserSessionId,
    ) -> BrowserTransportFuture<'_, BrowserSessionSnapshot> {
        let session_id = session_id.clone();
        let service = self.service.clone();
        Box::pin(self.run(async move {
            service
                .session_snapshot(&session_id)
                .await
                .map_err(Into::into)
        }))
    }

    fn ledger(
        &self,
        session_id: &BrowserSessionId,
    ) -> BrowserTransportFuture<'_, Vec<BrowserActionRecord>> {
        let session_id = session_id.clone();
        let service = self.service.clone();
        Box::pin(self.run(async move { Ok(service.ledger(&session_id).await) }))
    }

    fn element_source_at(
        &self,
        tab_id: &BrowserTabId,
        x: f64,
        y: f64,
    ) -> BrowserTransportFuture<'_, BrowserElementSource> {
        let tab_id = tab_id.clone();
        let service = self.service.clone();
        Box::pin(self.run(async move {
            service
                .element_source_at(&tab_id, x, y)
                .await
                .map_err(Into::into)
        }))
    }

    fn set_downloads_enabled(&self, enabled: bool) -> BrowserTransportFuture<'_, ()> {
        let service = self.service.clone();
        Box::pin(self.run(async move {
            service.set_downloads_enabled(enabled).await;
            Ok(())
        }))
    }

    fn browser_profile_sources(&self) -> BrowserTransportFuture<'_, Vec<BrowserProfileSource>> {
        let service = self.service.clone();
        Box::pin(
            self.run(async move { service.browser_profile_sources().await.map_err(Into::into) }),
        )
    }

    fn import_browser_login_state(
        &self,
        request: BrowserLoginImportRequest,
    ) -> BrowserTransportFuture<'_, BrowserLoginImportReport> {
        let service = self.service.clone();
        Box::pin(self.run(async move {
            service
                .import_login_state(request)
                .await
                .map_err(Into::into)
        }))
    }

    fn clear_browser_data(&self) -> BrowserTransportFuture<'_, BrowserDataClearReport> {
        let service = self.service.clone();
        Box::pin(self.run(async move { service.clear_browser_data().await.map_err(Into::into) }))
    }

    fn cursor_at(
        &self,
        tab_id: &BrowserTabId,
        x: f64,
        y: f64,
    ) -> BrowserTransportFuture<'_, String> {
        let tab_id = tab_id.clone();
        let service = self.service.clone();
        Box::pin(
            self.run(async move { service.cursor_at(&tab_id, x, y).await.map_err(Into::into) }),
        )
    }

    fn find_in_page(
        &self,
        tab_id: &BrowserTabId,
        query: &str,
        forward: bool,
    ) -> BrowserTransportFuture<'_, (u32, u32)> {
        let tab_id = tab_id.clone();
        let query = query.to_string();
        let service = self.service.clone();
        Box::pin(self.run(async move {
            service
                .find_in_page(&tab_id, &query, forward)
                .await
                .map_err(Into::into)
        }))
    }

    fn clear_find_in_page(&self, tab_id: &BrowserTabId) -> BrowserTransportFuture<'_, ()> {
        let tab_id = tab_id.clone();
        let service = self.service.clone();
        Box::pin(self.run(async move {
            service.clear_find_in_page(&tab_id).await;
            Ok(())
        }))
    }

    fn highlight_source(
        &self,
        tab_id: &BrowserTabId,
        path: &str,
        line: u32,
    ) -> BrowserTransportFuture<'_, SourceElementMatch> {
        let tab_id = tab_id.clone();
        let path = path.to_string();
        let service = self.service.clone();
        Box::pin(self.run(async move {
            service
                .highlight_source(&tab_id, &path, line)
                .await
                .map_err(Into::into)
        }))
    }

    fn ensure_workspace_session(
        &self,
        workspace_id: &WorkspaceId,
    ) -> BrowserTransportFuture<'_, BrowserSessionId> {
        let workspace_id = workspace_id.clone();
        let service = self.service.clone();
        Box::pin(self.run(async move {
            service
                .ensure_session(
                    BrowserSessionKey::Workspace(workspace_id.clone()),
                    Some(workspace_id),
                )
                .await
                .map_err(Into::into)
        }))
    }

    fn create_tab(
        &self,
        session_id: &BrowserSessionId,
        url: Option<&str>,
    ) -> BrowserTransportFuture<'_, BrowserTab> {
        let session_id = session_id.clone();
        let url = url.map(str::to_string);
        let service = self.service.clone();
        Box::pin(self.run(async move {
            let tab_id = service
                .create_tab(&session_id, url.as_deref(), BrowserTabOwner::User)
                .await?;
            let snapshot = service.session_snapshot(&session_id).await?;
            snapshot
                .session
                .tabs
                .into_iter()
                .find(|tab| tab.tab_id == tab_id)
                .ok_or_else(|| {
                    BrowserTransportError::new(
                        "browser_tab_missing",
                        "the browser tab vanished immediately after it was created",
                    )
                })
        }))
    }

    fn close_tab(&self, tab_id: &BrowserTabId) -> BrowserTransportFuture<'_, ()> {
        let tab_id = tab_id.clone();
        let service = self.service.clone();
        Box::pin(self.run(async move { service.close_tab(&tab_id).await.map_err(Into::into) }))
    }

    fn select_tab(
        &self,
        session_id: &BrowserSessionId,
        tab_id: &BrowserTabId,
    ) -> BrowserTransportFuture<'_, ()> {
        let session_id = session_id.clone();
        let tab_id = tab_id.clone();
        let service = self.service.clone();
        Box::pin(self.run(async move {
            service
                .select_tab(&session_id, &tab_id)
                .await
                .map_err(Into::into)
        }))
    }

    fn set_viewport(
        &self,
        tab_id: &BrowserTabId,
        width: u32,
        height: u32,
        device_scale_factor: f64,
    ) -> BrowserTransportFuture<'_, ()> {
        let tab_id = tab_id.clone();
        let service = self.service.clone();
        Box::pin(self.run(async move {
            service
                .set_viewport(&tab_id, width, height, device_scale_factor)
                .await
                .map_err(Into::into)
        }))
    }

    fn dispatch_input(
        &self,
        tab_id: &BrowserTabId,
        input: BrowserInput,
    ) -> BrowserTransportFuture<'_, ()> {
        let tab_id = tab_id.clone();
        let service = self.service.clone();
        Box::pin(self.run(async move {
            service
                .dispatch_input(&tab_id, input)
                .await
                .map_err(Into::into)
        }))
    }

    fn navigate(&self, tab_id: &BrowserTabId, url: &str) -> BrowserTransportFuture<'_, ()> {
        let tab_id = tab_id.clone();
        let url = url.to_string();
        let service = self.service.clone();
        Box::pin(self.run(async move { service.navigate(&tab_id, &url).await.map_err(Into::into) }))
    }

    fn reload(&self, tab_id: &BrowserTabId, ignore_cache: bool) -> BrowserTransportFuture<'_, ()> {
        let tab_id = tab_id.clone();
        let service = self.service.clone();
        Box::pin(self.run(async move {
            service
                .reload(&tab_id, ignore_cache)
                .await
                .map_err(Into::into)
        }))
    }

    fn go_back(&self, tab_id: &BrowserTabId) -> BrowserTransportFuture<'_, ()> {
        let tab_id = tab_id.clone();
        let service = self.service.clone();
        Box::pin(self.run(async move { service.go_back(&tab_id).await.map_err(Into::into) }))
    }

    fn go_forward(&self, tab_id: &BrowserTabId) -> BrowserTransportFuture<'_, ()> {
        let tab_id = tab_id.clone();
        let service = self.service.clone();
        Box::pin(self.run(async move { service.go_forward(&tab_id).await.map_err(Into::into) }))
    }

    fn favicon(
        &self,
        tab_id: &BrowserTabId,
    ) -> BrowserTransportFuture<'_, Option<vibex_browser::BrowserFavicon>> {
        let tab_id = tab_id.clone();
        let service = self.service.clone();
        Box::pin(self.run(async move { service.favicon(&tab_id).await.map_err(Into::into) }))
    }

    fn selection_text(&self, tab_id: &BrowserTabId) -> BrowserTransportFuture<'_, String> {
        let tab_id = tab_id.clone();
        let service = self.service.clone();
        Box::pin(self.run(async move { service.selection_text(&tab_id).await.map_err(Into::into) }))
    }

    fn select_menu_at(
        &self,
        tab_id: &BrowserTabId,
        x: f64,
        y: f64,
    ) -> BrowserTransportFuture<'_, Option<BrowserSelectMenu>> {
        let tab_id = tab_id.clone();
        let service = self.service.clone();
        Box::pin(self.run(async move {
            service
                .select_menu_at(&tab_id, x, y)
                .await
                .map_err(Into::into)
        }))
    }

    fn choose_select_option(
        &self,
        tab_id: &BrowserTabId,
        index: u32,
        value: &str,
    ) -> BrowserTransportFuture<'_, ()> {
        let tab_id = tab_id.clone();
        let value = value.to_string();
        let service = self.service.clone();
        Box::pin(self.run(async move {
            service
                .choose_select_option(&tab_id, index, &value)
                .await
                .map_err(Into::into)
        }))
    }

    fn subscribe_frames(
        &self,
        tab_id: &BrowserTabId,
        quality: BrowserCaptureQuality,
    ) -> BrowserTransportFuture<'_, BrowserFrameStream> {
        let tab_id = tab_id.clone();
        let service = self.service.clone();
        let runtime = self.runtime.clone();
        Box::pin(self.run(async move {
            let subscription = service.subscribe_frames(&tab_id, quality).await?;
            Ok(BrowserFrameStream::Local(LocalFrameStream {
                subscription,
                runtime,
            }))
        }))
    }

    fn stop_screencast(&self, tab_id: &BrowserTabId) -> BrowserTransportFuture<'_, ()> {
        let tab_id = tab_id.clone();
        let service = self.service.clone();
        Box::pin(self.run(async move {
            service.stop_screencast(&tab_id).await;
            Ok(())
        }))
    }

    fn resolve_dialog(
        &self,
        tab_id: &BrowserTabId,
        accept: bool,
        prompt_text: Option<&str>,
    ) -> BrowserTransportFuture<'_, ()> {
        let tab_id = tab_id.clone();
        let prompt_text = prompt_text.map(str::to_string);
        let service = self.service.clone();
        Box::pin(self.run(async move {
            service
                .handle_dialog(&tab_id, accept, prompt_text.as_deref())
                .await
                .map_err(Into::into)
        }))
    }

    fn resume_agent_operations(
        &self,
        session_id: &BrowserSessionId,
    ) -> BrowserTransportFuture<'_, ()> {
        let session_id = session_id.clone();
        let service = self.service.clone();
        Box::pin(self.run(async move {
            service.resume_agent_operations(&session_id).await;
            Ok(())
        }))
    }
}

/// Browser transport backed by a paired authority over Remote v2.
///
/// Streams live screencast frames via `RemoteAttachmentKind::Browser` and
/// forwards all panel navigation, input, viewport, dialog, and profile
/// operations over `RemoteWorkbenchRequest::BrowserRpc`. When connected to an
/// older runtime that does not advertise `browser_frames`, `supports_live_panel`
/// returns `false` and the panel degrades with an explicit message.
#[derive(Clone)]
pub struct RemoteBrowserTransport {
    backend: Arc<dyn BrowserBackend>,
    /// The runtime Remote v2 browser RPCs must be polled inside when called
    /// from GPUI's executor. See [`runtime_context`].
    runtime: Handle,
    live_panel_supported: bool,
}

impl RemoteBrowserTransport {
    pub fn new(backend: Arc<dyn BrowserBackend>, runtime: Handle) -> Self {
        Self {
            backend,
            runtime,
            live_panel_supported: true,
        }
    }

    pub fn with_live_panel_supported(mut self, supported: bool) -> Self {
        self.live_panel_supported = supported;
        self
    }

    fn run<'a, T: 'a>(
        &'a self,
        future: impl Future<Output = T> + 'a,
    ) -> impl Future<Output = T> + 'a {
        runtime_context(self.runtime.clone(), future)
    }
}

impl BrowserTransport for RemoteBrowserTransport {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn supports_live_panel(&self) -> bool {
        self.live_panel_supported
    }

    fn availability(&self) -> BrowserTransportFuture<'_, BrowserAvailability> {
        let backend = self.backend.clone();
        Box::pin(self.run(async move { backend.browser_availability().await.map_err(Into::into) }))
    }

    fn list_sessions(&self) -> BrowserTransportFuture<'_, Vec<BrowserSession>> {
        let backend = self.backend.clone();
        Box::pin(self.run(async move { backend.list_browser_sessions().await.map_err(Into::into) }))
    }

    fn session_snapshot(
        &self,
        session_id: &BrowserSessionId,
    ) -> BrowserTransportFuture<'_, BrowserSessionSnapshot> {
        let backend = self.backend.clone();
        let session_id = session_id.clone();
        Box::pin(self.run(async move {
            backend
                .browser_session_snapshot(session_id)
                .await
                .map_err(Into::into)
        }))
    }

    fn ledger(
        &self,
        session_id: &BrowserSessionId,
    ) -> BrowserTransportFuture<'_, Vec<BrowserActionRecord>> {
        let backend = self.backend.clone();
        let session_id = session_id.clone();
        Box::pin(
            self.run(async move { backend.browser_ledger(session_id).await.map_err(Into::into) }),
        )
    }

    fn set_downloads_enabled(&self, enabled: bool) -> BrowserTransportFuture<'_, ()> {
        let backend = self.backend.clone();
        Box::pin(self.run(async move {
            backend
                .set_browser_downloads_enabled(MutationRequest::new(enabled))
                .await
                .map_err(Into::into)
        }))
    }

    fn browser_profile_sources(&self) -> BrowserTransportFuture<'_, Vec<BrowserProfileSource>> {
        let backend = self.backend.clone();
        Box::pin(
            self.run(async move { backend.browser_profile_sources().await.map_err(Into::into) }),
        )
    }

    fn import_browser_login_state(
        &self,
        request: BrowserLoginImportRequest,
    ) -> BrowserTransportFuture<'_, BrowserLoginImportReport> {
        let backend = self.backend.clone();
        Box::pin(self.run(async move {
            backend
                .import_browser_login_state(MutationRequest::new(request))
                .await
                .map_err(Into::into)
        }))
    }

    fn clear_browser_data(&self) -> BrowserTransportFuture<'_, BrowserDataClearReport> {
        let backend = self.backend.clone();
        Box::pin(self.run(async move {
            backend
                .clear_browser_data(MutationRequest::new(()))
                .await
                .map_err(Into::into)
        }))
    }

    fn cursor_at(
        &self,
        tab_id: &BrowserTabId,
        x: f64,
        y: f64,
    ) -> BrowserTransportFuture<'_, String> {
        let backend = self.backend.clone();
        let tab_id = tab_id.clone();
        Box::pin(self.run(async move {
            backend
                .browser_cursor_at(tab_id, x, y)
                .await
                .map_err(Into::into)
        }))
    }

    fn find_in_page(
        &self,
        tab_id: &BrowserTabId,
        query: &str,
        forward: bool,
    ) -> BrowserTransportFuture<'_, (u32, u32)> {
        let backend = self.backend.clone();
        let tab_id = tab_id.clone();
        let query = query.to_string();
        Box::pin(self.run(async move {
            backend
                .find_in_browser_page(tab_id, query, forward)
                .await
                .map_err(Into::into)
        }))
    }

    fn clear_find_in_page(&self, tab_id: &BrowserTabId) -> BrowserTransportFuture<'_, ()> {
        let backend = self.backend.clone();
        let tab_id = tab_id.clone();
        Box::pin(self.run(async move {
            backend
                .clear_find_in_browser_page(MutationRequest::new(tab_id))
                .await
                .map_err(Into::into)
        }))
    }

    fn highlight_source(
        &self,
        tab_id: &BrowserTabId,
        path: &str,
        line: u32,
    ) -> BrowserTransportFuture<'_, SourceElementMatch> {
        let backend = self.backend.clone();
        let tab_id = tab_id.clone();
        let path = path.to_string();
        Box::pin(self.run(async move {
            backend
                .highlight_browser_source(MutationRequest::new((tab_id, path, line)))
                .await
                .map_err(Into::into)
        }))
    }

    fn element_source_at(
        &self,
        tab_id: &BrowserTabId,
        x: f64,
        y: f64,
    ) -> BrowserTransportFuture<'_, BrowserElementSource> {
        let backend = self.backend.clone();
        let tab_id = tab_id.clone();
        Box::pin(self.run(async move {
            backend
                .browser_element_source_at(tab_id, x, y)
                .await
                .map_err(Into::into)
        }))
    }

    fn ensure_workspace_session(
        &self,
        workspace_id: &WorkspaceId,
    ) -> BrowserTransportFuture<'_, BrowserSessionId> {
        let backend = self.backend.clone();
        let workspace_id = workspace_id.clone();
        Box::pin(self.run(async move {
            backend
                .ensure_browser_session(MutationRequest::new(BrowserSessionOpenRequest {
                    workspace_id: Some(workspace_id),
                    agent_session_id: None,
                }))
                .await
                .map_err(Into::into)
        }))
    }

    fn create_tab(
        &self,
        session_id: &BrowserSessionId,
        url: Option<&str>,
    ) -> BrowserTransportFuture<'_, BrowserTab> {
        let backend = self.backend.clone();
        let session_id = session_id.clone();
        let url = url.map(str::to_string);
        Box::pin(self.run(async move {
            backend
                .create_browser_tab(MutationRequest::new(BrowserTabOpenRequest {
                    session_id,
                    url,
                }))
                .await
                .map_err(Into::into)
        }))
    }

    fn close_tab(&self, tab_id: &BrowserTabId) -> BrowserTransportFuture<'_, ()> {
        let backend = self.backend.clone();
        let tab_id = tab_id.clone();
        Box::pin(self.run(async move {
            backend
                .close_browser_tab(MutationRequest::new(tab_id))
                .await
                .map_err(Into::into)
        }))
    }

    fn select_tab(
        &self,
        session_id: &BrowserSessionId,
        tab_id: &BrowserTabId,
    ) -> BrowserTransportFuture<'_, ()> {
        let backend = self.backend.clone();
        let session_id = session_id.clone();
        let tab_id = tab_id.clone();
        Box::pin(self.run(async move {
            backend
                .select_browser_tab(MutationRequest::new(BrowserTabSelection {
                    session_id,
                    tab_id,
                }))
                .await
                .map_err(Into::into)
        }))
    }

    fn set_viewport(
        &self,
        tab_id: &BrowserTabId,
        width: u32,
        height: u32,
        device_scale_factor: f64,
    ) -> BrowserTransportFuture<'_, ()> {
        let backend = self.backend.clone();
        let tab_id = tab_id.clone();
        Box::pin(self.run(async move {
            backend
                .set_browser_viewport(MutationRequest::new(BrowserViewportRequest {
                    tab_id,
                    width,
                    height,
                    device_scale_factor,
                }))
                .await
                .map_err(Into::into)
        }))
    }

    fn dispatch_input(
        &self,
        tab_id: &BrowserTabId,
        input: BrowserInput,
    ) -> BrowserTransportFuture<'_, ()> {
        let Some(payload) = input_to_payload(&input) else {
            return Box::pin(async { Ok(()) });
        };
        let backend = self.backend.clone();
        let tab_id = tab_id.clone();
        Box::pin(self.run(async move {
            backend
                .send_browser_input(MutationRequest::new(BrowserInputRequest {
                    tab_id,
                    input: payload,
                }))
                .await
                .map_err(Into::into)
        }))
    }

    fn navigate(&self, tab_id: &BrowserTabId, url: &str) -> BrowserTransportFuture<'_, ()> {
        let backend = self.backend.clone();
        let tab_id = tab_id.clone();
        let url = url.to_string();
        Box::pin(self.run(async move {
            backend
                .navigate_browser_tab(MutationRequest::new((tab_id, url)))
                .await
                .map_err(Into::into)
        }))
    }

    fn reload(&self, tab_id: &BrowserTabId, ignore_cache: bool) -> BrowserTransportFuture<'_, ()> {
        let backend = self.backend.clone();
        let tab_id = tab_id.clone();
        Box::pin(self.run(async move {
            backend
                .reload_browser_tab(MutationRequest::new((tab_id, ignore_cache)))
                .await
                .map_err(Into::into)
        }))
    }

    fn go_back(&self, tab_id: &BrowserTabId) -> BrowserTransportFuture<'_, ()> {
        let backend = self.backend.clone();
        let tab_id = tab_id.clone();
        Box::pin(self.run(async move {
            backend
                .go_back_browser_tab(MutationRequest::new(tab_id))
                .await
                .map_err(Into::into)
        }))
    }

    fn go_forward(&self, tab_id: &BrowserTabId) -> BrowserTransportFuture<'_, ()> {
        let backend = self.backend.clone();
        let tab_id = tab_id.clone();
        Box::pin(self.run(async move {
            backend
                .go_forward_browser_tab(MutationRequest::new(tab_id))
                .await
                .map_err(Into::into)
        }))
    }

    fn favicon(
        &self,
        tab_id: &BrowserTabId,
    ) -> BrowserTransportFuture<'_, Option<vibex_browser::BrowserFavicon>> {
        let backend = self.backend.clone();
        let tab_id = tab_id.clone();
        Box::pin(self.run(async move {
            backend
                .browser_tab_favicon(tab_id)
                .await
                .map_err(Into::into)
        }))
    }

    fn selection_text(&self, tab_id: &BrowserTabId) -> BrowserTransportFuture<'_, String> {
        let backend = self.backend.clone();
        let tab_id = tab_id.clone();
        Box::pin(self.run(async move {
            backend
                .browser_selection_text(tab_id)
                .await
                .map_err(Into::into)
        }))
    }

    fn select_menu_at(
        &self,
        tab_id: &BrowserTabId,
        x: f64,
        y: f64,
    ) -> BrowserTransportFuture<'_, Option<BrowserSelectMenu>> {
        let backend = self.backend.clone();
        let tab_id = tab_id.clone();
        Box::pin(self.run(async move {
            backend
                .browser_select_menu_at(tab_id, x, y)
                .await
                .map_err(Into::into)
        }))
    }

    fn choose_select_option(
        &self,
        tab_id: &BrowserTabId,
        index: u32,
        value: &str,
    ) -> BrowserTransportFuture<'_, ()> {
        let backend = self.backend.clone();
        let tab_id = tab_id.clone();
        let value = value.to_string();
        Box::pin(self.run(async move {
            backend
                .choose_browser_select_option(MutationRequest::new((tab_id, index, value)))
                .await
                .map_err(Into::into)
        }))
    }

    fn subscribe_frames(
        &self,
        tab_id: &BrowserTabId,
        quality: BrowserCaptureQuality,
    ) -> BrowserTransportFuture<'_, BrowserFrameStream> {
        if !self.live_panel_supported {
            return Box::pin(async move { Ok(BrowserFrameStream::Unavailable) });
        }
        let backend = self.backend.clone();
        let runtime = self.runtime.clone();
        let tab_id = tab_id.clone();
        Box::pin(self.run(async move {
            let subscription = backend
                .subscribe_browser_frames_with_quality(tab_id, 0, quality)
                .map_err(BrowserTransportError::from)?;
            Ok(BrowserFrameStream::Remote(RemoteFrameStream {
                subscription,
                runtime,
                dropped_frames: 0,
            }))
        }))
    }

    fn stop_screencast(&self, tab_id: &BrowserTabId) -> BrowserTransportFuture<'_, ()> {
        let backend = self.backend.clone();
        let tab_id = tab_id.clone();
        Box::pin(self.run(async move {
            backend
                .stop_browser_screencast(tab_id)
                .await
                .map_err(Into::into)
        }))
    }

    fn resolve_dialog(
        &self,
        tab_id: &BrowserTabId,
        accept: bool,
        prompt_text: Option<&str>,
    ) -> BrowserTransportFuture<'_, ()> {
        let backend = self.backend.clone();
        let tab_id = tab_id.clone();
        let prompt_text = prompt_text.map(str::to_string);
        Box::pin(self.run(async move {
            backend
                .resolve_browser_dialog(MutationRequest::new(BrowserDialogResolution {
                    tab_id,
                    accept,
                    prompt_text,
                }))
                .await
                .map_err(Into::into)
        }))
    }

    fn resume_agent_operations(
        &self,
        session_id: &BrowserSessionId,
    ) -> BrowserTransportFuture<'_, ()> {
        let backend = self.backend.clone();
        let session_id = session_id.clone();
        Box::pin(self.run(async move {
            backend
                .resume_browser_agent_operations(MutationRequest::new(session_id))
                .await
                .map_err(Into::into)
        }))
    }
}

/// Converts a surface input event into the wire payload the backend carries.
pub fn input_to_payload(input: &BrowserInput) -> Option<BrowserInputPayload> {
    Some(match input {
        BrowserInput::MouseMove { x, y, buttons } => BrowserInputPayload::MouseMove {
            x: *x,
            y: *y,
            buttons: *buttons,
        },
        BrowserInput::MouseDown {
            x,
            y,
            button,
            click_count,
            modifiers,
        } => BrowserInputPayload::MouseDown {
            x: *x,
            y: *y,
            button: button.clone(),
            click_count: *click_count,
            modifiers: *modifiers,
        },
        BrowserInput::MouseUp {
            x,
            y,
            button,
            click_count,
            modifiers,
        } => BrowserInputPayload::MouseUp {
            x: *x,
            y: *y,
            button: button.clone(),
            click_count: *click_count,
            modifiers: *modifiers,
        },
        BrowserInput::Wheel {
            x,
            y,
            delta_x,
            delta_y,
        } => BrowserInputPayload::Wheel {
            x: *x,
            y: *y,
            delta_x: *delta_x,
            delta_y: *delta_y,
        },
        BrowserInput::Key {
            event_type,
            key,
            code,
            text,
            modifiers,
            windows_key_code,
        } => BrowserInputPayload::Key {
            event_type: event_type.clone(),
            key: key.clone(),
            code: code.clone(),
            text: text.clone(),
            modifiers: *modifiers,
            windows_key_code: *windows_key_code,
        },
        BrowserInput::InsertText { text } => BrowserInputPayload::InsertText { text: text.clone() },
        // Resize travels through its own method so the viewport is debounced in
        // one place.
        BrowserInput::Resize { .. } => return None,
    })
}

/// Converts a wire payload back into a surface input event.
pub fn payload_to_input(payload: &BrowserInputPayload) -> BrowserInput {
    match payload {
        BrowserInputPayload::MouseMove { x, y, buttons } => BrowserInput::MouseMove {
            x: *x,
            y: *y,
            buttons: *buttons,
        },
        BrowserInputPayload::MouseDown {
            x,
            y,
            button,
            click_count,
            modifiers,
        } => BrowserInput::MouseDown {
            x: *x,
            y: *y,
            button: button.clone(),
            click_count: *click_count,
            modifiers: *modifiers,
        },
        BrowserInputPayload::MouseUp {
            x,
            y,
            button,
            click_count,
            modifiers,
        } => BrowserInput::MouseUp {
            x: *x,
            y: *y,
            button: button.clone(),
            click_count: *click_count,
            modifiers: *modifiers,
        },
        BrowserInputPayload::Wheel {
            x,
            y,
            delta_x,
            delta_y,
        } => BrowserInput::Wheel {
            x: *x,
            y: *y,
            delta_x: *delta_x,
            delta_y: *delta_y,
        },
        BrowserInputPayload::Key {
            event_type,
            key,
            code,
            text,
            modifiers,
            windows_key_code,
        } => BrowserInput::Key {
            event_type: event_type.clone(),
            key: key.clone(),
            code: code.clone(),
            text: text.clone(),
            modifiers: *modifiers,
            windows_key_code: *windows_key_code,
        },
        BrowserInputPayload::InsertText { text } => BrowserInput::InsertText { text: text.clone() },
    }
}

/// The tier an Agent session gets. Kept here so the panel and the runtime agree.
pub fn tool_tier_for_session(_session: Option<&VibexSessionId>) -> BrowserToolTier {
    BrowserToolTier::Fine
}

#[cfg(test)]
mod tests {
    use std::time::Duration;
    use vibex_core::BrowserUnavailableReason;

    use super::*;

    /// Drives a future on the calling thread, which — like GPUI's executor, and
    /// unlike a Tokio worker — has no Tokio context installed.
    fn drive_outside_tokio<F: Future>(future: F) -> F::Output {
        struct ThreadWaker(std::thread::Thread);
        impl std::task::Wake for ThreadWaker {
            fn wake(self: Arc<Self>) {
                self.0.unpark();
            }

            fn wake_by_ref(self: &Arc<Self>) {
                self.0.unpark();
            }
        }

        let waker = std::task::Waker::from(Arc::new(ThreadWaker(std::thread::current())));
        let mut context = TaskContext::from_waker(&waker);
        let mut future = Box::pin(future);
        loop {
            match future.as_mut().poll(&mut context) {
                Poll::Ready(output) => return output,
                // Parks can return spuriously; the loop simply polls again.
                Poll::Pending => std::thread::park(),
            }
        }
    }

    /// Runs `browser_evaluate` through the transport and returns the outcome's
    /// text, for the live assertions that need to read the page.
    async fn evaluate(
        transport: &LocalBrowserTransport,
        session_id: &BrowserSessionId,
        tab_id: &BrowserTabId,
        script: &str,
    ) -> String {
        let context = vibex_browser::BrowserToolContext {
            session_id: session_id.clone(),
            agent_session_id: None,
            workspace_id: None,
            authorized_roots: Vec::new(),
            tier: BrowserToolTier::Fine,
            approved_origins: Vec::new(),
        };
        let outcome = transport
            .run(transport.service().call_tool(
                &context,
                "browser_evaluate",
                &serde_json::json!({ "tab_id": tab_id.as_str(), "script": script }),
            ))
            .await;
        assert!(
            !outcome.is_error,
            "browser_evaluate failed: {}",
            outcome.text
        );
        outcome.text
    }

    fn test_runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("a Tokio runtime for the test")
    }

    /// Stops the browser and removes the throwaway profile when the test ends —
    /// including the panicking path, so a failure cannot leave a Chrome process
    /// tree behind.
    struct BrowserCleanup {
        runtime: tokio::runtime::Runtime,
        service: BrowserService,
        home: std::path::PathBuf,
    }

    impl Drop for BrowserCleanup {
        fn drop(&mut self) {
            self.runtime.block_on(self.service.shutdown());
            let _ = std::fs::remove_dir_all(&self.home);
        }
    }

    /// The context adapter is what keeps the panel's first click from panicking.
    ///
    /// Spawning a process is the operation that used to blow up: tokio opens a
    /// pidfd and registers it with the reactor, so outside a runtime it panics
    /// with "there is no reactor running". The timer covers the deadlines every
    /// CDP command carries.
    #[test]
    fn runtime_bound_work_runs_when_polled_from_a_foreign_executor() {
        let runtime = test_runtime();
        let outcome = drive_outside_tokio(runtime_context(runtime.handle().clone(), async {
            let mut command = if cfg!(windows) {
                let mut command = tokio::process::Command::new("cmd");
                command.args(["/C", "exit", "0"]);
                command
            } else {
                tokio::process::Command::new("true")
            };
            let status = command.status().await.expect("the probe process runs");
            let deadline_held = tokio::time::timeout(Duration::from_secs(5), async {
                tokio::time::sleep(Duration::from_millis(1)).await;
            })
            .await
            .is_ok();
            status.success() && deadline_held
        }));
        assert!(
            outcome,
            "a runtime-bound future must complete when the adapter installs the context"
        );
        runtime.shutdown_background();
    }

    /// The crash the panel hit: `ensure_session` launches the system Chrome, and
    /// `create_tab` drives CDP. Polled from a thread with no Tokio context — the
    /// situation GPUI's executor creates — the whole chain must work, which is
    /// what the reported `there is no reactor running` panic was about.
    ///
    /// Machines without a system Chrome cannot prove anything here, and the
    /// feature is explicitly unavailable there, so the test steps aside.
    #[test]
    fn the_panel_can_open_a_browser_session_from_a_foreign_executor() {
        if vibex_browser::discovery::installation_by_id(None).is_none() {
            eprintln!("no system browser installed; skipping the browser transport test");
            return;
        }
        let runtime = test_runtime();
        let home = std::env::temp_dir().join(format!(
            "vibex-browser-transport-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&home);
        let service = BrowserService::new(vibex_browser::BrowserServiceConfig::new(&home));
        let transport = LocalBrowserTransport::new(service.clone(), runtime.handle().clone());
        let workspace = WorkspaceId::new();
        let _cleanup = BrowserCleanup {
            runtime,
            service,
            home,
        };

        let outcome = drive_outside_tokio(async {
            let session = transport.ensure_workspace_session(&workspace).await?;
            let tab = transport.create_tab(&session, Some("about:blank")).await?;
            transport.set_viewport(&tab.tab_id, 800, 600, 1.0).await?;
            let mut frames = transport
                .subscribe_frames(&tab.tab_id, BrowserCaptureQuality::Standard)
                .await?;
            // The pump awaits frames outside the transport, so the stream has to
            // install the context itself: an arriving frame acks from a Tokio
            // task. A blank page paints, so the first frame is what proves it.
            let frame = frames.next().await;
            assert!(
                frame.is_some(),
                "the first screencast frame should arrive for a painted page"
            );
            // The panel's clipboard path needs the page's own selection, which
            // headless Chrome never puts on the system clipboard.
            transport
                .run(transport.service().call_tool(
                    &vibex_browser::BrowserToolContext {
                        session_id: session.clone(),
                        agent_session_id: None,
                        workspace_id: None,
                        authorized_roots: Vec::new(),
                        tier: BrowserToolTier::Fine,
                        approved_origins: Vec::new(),
                    },
                    "browser_evaluate",
                    &serde_json::json!({
                        "tab_id": tab.tab_id.as_str(),
                        "script": "document.body.innerText = 'select me'; \
                                    const range = document.createRange(); \
                                    range.selectNodeContents(document.body); \
                                    window.getSelection().removeAllRanges(); \
                                    window.getSelection().addRange(range);",
                    }),
                ))
                .await;
            let selection = transport.selection_text(&tab.tab_id).await?;
            assert_eq!(selection.trim(), "select me", "the selection is readable");

            // A `<select>` popup is browser UI, so the panel draws its own; the
            // transport has to find the element and apply the choice.
            transport
                .run(transport.service().call_tool(
                    &vibex_browser::BrowserToolContext {
                        session_id: session.clone(),
                        agent_session_id: None,
                        workspace_id: None,
                        authorized_roots: Vec::new(),
                        tier: BrowserToolTier::Fine,
                        approved_origins: Vec::new(),
                    },
                    "browser_evaluate",
                    &serde_json::json!({
                        "tab_id": tab.tab_id.as_str(),
                        "script": "document.body.innerHTML = \
                            '<select style=\"position:absolute;left:20px;top:20px\">' + \
                            '<option value=\"a\">Alpha</option>' + \
                            '<option value=\"b\">Beta</option></select>';",
                    }),
                ))
                .await;
            let menu = transport.select_menu_at(&tab.tab_id, 30.0, 30.0).await?;
            let menu = menu.expect("the select under the point is found");
            let labels: Vec<String> = menu.options.iter().map(|o| o.label.clone()).collect();
            assert_eq!(labels, vec!["Alpha".to_string(), "Beta".to_string()]);
            transport
                .choose_select_option(&tab.tab_id, menu.index, "b")
                .await?;
            let after = transport
                .select_menu_at(&tab.tab_id, 30.0, 30.0)
                .await?
                .expect("the select is still there");
            assert_eq!(after.value, "b", "the choice reached the page");
            assert!(
                transport
                    .select_menu_at(&tab.tab_id, 700.0, 500.0)
                    .await?
                    .is_none(),
                "a point with no select is not a menu"
            );

            // A wheel in the DOM convention moves the page the way the sign
            // says: positive `deltaY` scrolls down. The panel flips GPUI's sign
            // before it reaches here, and this is what pins the flip.
            evaluate(
                &transport,
                &session,
                &tab.tab_id,
                "window.__events = []; \
                 addEventListener('wheel', (e) => window.__events.push('wheel:' + e.deltaY)); \
                 addEventListener('mousemove', (e) => window.__events.push('move:' + e.buttons)); \
                 document.body.innerHTML = '<div style=\"height:5000px\">tall</div>'; \
                 window.scrollTo(0, 0); 'ready'",
            )
            .await;
            transport
                .dispatch_input(
                    &tab.tab_id,
                    BrowserInput::Wheel {
                        x: 100.0,
                        y: 100.0,
                        delta_x: 0.0,
                        delta_y: 300.0,
                    },
                )
                .await?;
            // A move with the button held has to say so, or Chrome never treats
            // it as a drag: a scrollbar or a text selection would stay dead.
            for input in [
                BrowserInput::MouseDown {
                    x: 100.0,
                    y: 100.0,
                    button: "left".to_string(),
                    click_count: 1,
                    modifiers: 0,
                },
                BrowserInput::MouseMove {
                    x: 140.0,
                    y: 160.0,
                    buttons: 1,
                },
                BrowserInput::MouseUp {
                    x: 140.0,
                    y: 160.0,
                    button: "left".to_string(),
                    click_count: 1,
                    modifiers: 0,
                },
            ] {
                transport.dispatch_input(&tab.tab_id, input).await?;
            }
            std::thread::sleep(Duration::from_millis(300));
            // Human input is not a takeover any more: a reader may click,
            // scroll and type while the Agent works, and the Agent keeps its
            // turn until the reader pauses it on purpose.
            assert!(
                !transport.service().agent_operations_aborted(&session).await,
                "a click or a wheel must not pause the Agent"
            );
            let seen = evaluate(
                &transport,
                &session,
                &tab.tab_id,
                "({ y: window.scrollY, events: window.__events })",
            )
            .await;
            assert!(
                seen.contains("wheel:300"),
                "a positive deltaY reaches the page: {seen}"
            );
            assert!(
                seen.contains("move:1"),
                "a held button travels with the move: {seen}"
            );
            assert!(
                seen.contains("\"y\":300"),
                "a positive deltaY scrolls the page down: {seen}"
            );
            // An HTTP auth challenge has no headless UI. Left unanswered it
            // suspends the request forever, so the runtime declines it and the
            // load finishes with a 401 the page can see.
            let auth = std::net::TcpListener::bind("127.0.0.1:0").expect("an auth server");
            let auth_port = auth.local_addr().expect("the auth address").port();
            std::thread::spawn(move || {
                if let Ok((mut stream, _)) = auth.accept() {
                    let _ = std::io::Write::write_all(
                        &mut stream,
                        b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"vibex\"\r\n                          Content-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                }
            });
            transport
                .navigate(&tab.tab_id, &format!("http://127.0.0.1:{auth_port}/"))
                .await?;
            // The body is polled without a Tokio context on purpose, so the
            // wait blocks the test thread between polls rather than using a
            // Tokio timer: the browser keeps making progress on its own threads.
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            let mut status = None;
            while std::time::Instant::now() < deadline {
                let snapshot = transport.session_snapshot(&session).await?;
                status = snapshot
                    .session
                    .tabs
                    .iter()
                    .find(|candidate| candidate.tab_id == tab.tab_id)
                    .map(|candidate| candidate.status);
                if status == Some(vibex_core::BrowserTabStatus::Ready) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            assert_eq!(
                status,
                Some(vibex_core::BrowserTabStatus::Ready),
                "an auth challenge must be declined, not left hanging"
            );

            // A permission prompt has no headless UI either. The browser
            // declines it rather than waiting for an answer nobody can give.
            let geolocation = transport
                .run(transport.service().call_tool(
                    &vibex_browser::BrowserToolContext {
                        session_id: session.clone(),
                        agent_session_id: None,
                        workspace_id: None,
                        authorized_roots: Vec::new(),
                        tier: BrowserToolTier::Fine,
                        approved_origins: Vec::new(),
                    },
                    "browser_evaluate",
                    &serde_json::json!({
                        "tab_id": tab.tab_id.as_str(),
                        "script": "new Promise((resolve) => { \
                            const timer = setTimeout(() => resolve('pending'), 4000); \
                            navigator.geolocation.getCurrentPosition( \
                              () => { clearTimeout(timer); resolve('granted'); }, \
                              (error) => { clearTimeout(timer); resolve('denied:' + error.code); }, \
                              { timeout: 3000 }); \
                        })",
                    }),
                ))
                .await;
            let text = format!("{geolocation:?}");
            assert!(
                text.contains("denied"),
                "a permission prompt must be declined, not left pending: {text}"
            );

            transport.stop_screencast(&tab.tab_id).await?;
            transport.close_tab(&tab.tab_id).await?;
            Ok::<(), BrowserTransportError>(())
        });

        outcome.expect("the panel drives the browser service from a foreign executor");
    }

    #[test]
    fn input_round_trips_through_the_wire_payload() {
        let inputs = [
            BrowserInput::MouseMove {
                x: 1.0,
                y: 2.0,
                buttons: 1,
            },
            BrowserInput::MouseDown {
                x: 3.0,
                y: 4.0,
                button: "left".to_string(),
                click_count: 1,
                modifiers: 2,
            },
            BrowserInput::MouseUp {
                x: 5.0,
                y: 6.0,
                button: "right".to_string(),
                click_count: 2,
                modifiers: 8,
            },
            BrowserInput::Wheel {
                x: 7.0,
                y: 8.0,
                delta_x: -1.0,
                delta_y: 120.0,
            },
            BrowserInput::Key {
                event_type: "keyDown".to_string(),
                key: "a".to_string(),
                code: "KeyA".to_string(),
                text: Some("a".to_string()),
                modifiers: 0,
                windows_key_code: 65,
            },
            BrowserInput::InsertText {
                text: "hello".to_string(),
            },
        ];
        for input in inputs {
            let payload = input_to_payload(&input).expect("input should convert");
            let restored = payload_to_input(&payload);
            assert_eq!(format!("{restored:?}"), format!("{input:?}"));
        }
    }

    #[test]
    fn resize_does_not_travel_as_an_input_payload() {
        assert!(
            input_to_payload(&BrowserInput::Resize {
                width: 100,
                height: 100,
                device_scale_factor: 1.0,
            })
            .is_none()
        );
    }

    #[test]
    fn unavailable_errors_are_recognized_as_reasons_not_failures() {
        assert!(BrowserTransportError::new("remote_browser_unavailable", "x").is_unavailable());
        assert!(BrowserTransportError::new("browser_unavailable", "x").is_unavailable());
        assert!(!BrowserTransportError::new("browser_tab_not_found", "x").is_unavailable());
    }

    struct ReactorRequiringBrowserBackend {
        session: BrowserSession,
    }

    impl BrowserBackend for ReactorRequiringBrowserBackend {
        fn browser_availability(&self) -> vibex_backend::BackendFuture<'_, BrowserAvailability> {
            Box::pin(async {
                let _ = tokio::time::timeout(Duration::from_secs(1), async {}).await;
                Ok(BrowserAvailability::unavailable(
                    BrowserUnavailableReason::RemoteRuntimeUnsupported,
                    None,
                ))
            })
        }

        fn list_browser_sessions(&self) -> vibex_backend::BackendFuture<'_, Vec<BrowserSession>> {
            let session = self.session.clone();
            Box::pin(async move {
                let _ = tokio::time::timeout(Duration::from_secs(1), async {}).await;
                Ok(vec![session])
            })
        }

        fn browser_session_snapshot(
            &self,
            _session_id: BrowserSessionId,
        ) -> vibex_backend::BackendFuture<'_, BrowserSessionSnapshot> {
            let session = self.session.clone();
            Box::pin(async move {
                let _ = tokio::time::timeout(Duration::from_secs(1), async {}).await;
                Ok(BrowserSessionSnapshot {
                    session,
                    ledger: Vec::new(),
                    availability: BrowserAvailability::unavailable(
                        BrowserUnavailableReason::RemoteRuntimeUnsupported,
                        None,
                    ),
                })
            })
        }

        fn browser_ledger(
            &self,
            _session_id: BrowserSessionId,
        ) -> vibex_backend::BackendFuture<'_, Vec<BrowserActionRecord>> {
            Box::pin(async move {
                let _ = tokio::time::timeout(Duration::from_secs(1), async {}).await;
                Ok(Vec::new())
            })
        }

        fn ensure_browser_session(
            &self,
            _request: vibex_backend::MutationRequest<vibex_backend::BrowserSessionOpenRequest>,
        ) -> vibex_backend::BackendFuture<'_, BrowserSessionId> {
            let id = self.session.session_id.clone();
            Box::pin(async move { Ok(id) })
        }

        fn create_browser_tab(
            &self,
            _request: vibex_backend::MutationRequest<vibex_backend::BrowserTabOpenRequest>,
        ) -> vibex_backend::BackendFuture<'_, BrowserTab> {
            Box::pin(async {
                Err(BackendError::unsupported(
                    "remote_browser_unavailable",
                    "unsupported",
                ))
            })
        }

        fn close_browser_tab(
            &self,
            _request: vibex_backend::MutationRequest<BrowserTabId>,
        ) -> vibex_backend::BackendFuture<'_, ()> {
            Box::pin(async { Ok(()) })
        }

        fn select_browser_tab(
            &self,
            _request: vibex_backend::MutationRequest<vibex_backend::BrowserTabSelection>,
        ) -> vibex_backend::BackendFuture<'_, ()> {
            Box::pin(async { Ok(()) })
        }

        fn subscribe_browser_frames(
            &self,
            _tab_id: BrowserTabId,
            _next_sequence: u64,
        ) -> vibex_backend::BackendResult<Box<dyn vibex_backend::BrowserFrameSubscription>>
        {
            Err(BackendError::unsupported(
                "remote_browser_unavailable",
                "unsupported",
            ))
        }

        fn set_browser_viewport(
            &self,
            _request: vibex_backend::MutationRequest<vibex_backend::BrowserViewportRequest>,
        ) -> vibex_backend::BackendFuture<'_, ()> {
            Box::pin(async { Ok(()) })
        }

        fn send_browser_input(
            &self,
            _request: vibex_backend::MutationRequest<vibex_backend::BrowserInputRequest>,
        ) -> vibex_backend::BackendFuture<'_, ()> {
            Box::pin(async { Ok(()) })
        }

        fn resolve_browser_dialog(
            &self,
            _request: vibex_backend::MutationRequest<vibex_backend::BrowserDialogResolution>,
        ) -> vibex_backend::BackendFuture<'_, ()> {
            Box::pin(async { Ok(()) })
        }

        fn stop_browser_screencast(
            &self,
            _tab_id: BrowserTabId,
        ) -> vibex_backend::BackendFuture<'_, ()> {
            Box::pin(async { Ok(()) })
        }
    }

    #[test]
    fn remote_browser_transport_enters_tokio_runtime_when_polled_from_a_foreign_executor() {
        let runtime = test_runtime();
        let session_id = BrowserSessionId::new();
        let session = BrowserSession {
            session_id: session_id.clone(),
            workspace_id: None,
            tabs: Vec::new(),
            active_tab_id: None,
            agent_tab_id: None,
            execution_source: vibex_core::BrowserExecutionSource::User,
            user_engaged: false,
            recording: false,
            created_at_ms: 1,
            last_activity_at_ms: 1,
        };
        let backend: Arc<dyn BrowserBackend> = Arc::new(ReactorRequiringBrowserBackend { session });
        let transport = RemoteBrowserTransport::new(backend, runtime.handle().clone());

        drive_outside_tokio(async {
            let sessions = transport
                .list_sessions()
                .await
                .expect("list_sessions should enter the tokio runtime");
            assert_eq!(sessions.len(), 1);
            assert_eq!(sessions[0].session_id, session_id);

            let snapshot = transport
                .session_snapshot(&session_id)
                .await
                .expect("session_snapshot should enter the tokio runtime");
            assert_eq!(snapshot.session.session_id, session_id);

            let ledger = transport
                .ledger(&session_id)
                .await
                .expect("ledger should enter the tokio runtime");
            assert!(ledger.is_empty());
        });
        runtime.shutdown_background();
    }
}
