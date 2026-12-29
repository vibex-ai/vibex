//! Authority-agnostic terminal transport for the desktop terminal surface.
//!
//! The surface renders raw PTY bytes but never owns the process. Native mode
//! serves those bytes from an in-process [`TerminalManager`]; remote mode
//! serves the same contract from the paired runtime through
//! [`TerminalBackend`]. Keeping both behind [`TerminalTransport`] lets the
//! surface render an authoritative terminal without knowing which runtime owns
//! it.

use std::{
    collections::{BTreeMap, VecDeque},
    future::Future,
    path::Path,
    pin::Pin,
    sync::{Arc, Mutex, MutexGuard},
    task::{Context as TaskContext, Poll},
    time::Duration,
};

use tokio::runtime::Handle;
use vibex_backend::{
    BackendError, BackendErrorKind, MutationRequest, TerminalBackend, TerminalFrame,
    TerminalFrameBatch,
};
use vibex_content::TERMINAL_RAW_BUFFER_BYTES;
use vibex_core::{
    TerminalCreateRequest, TerminalId, TerminalResizeRequest, TerminalSession, TerminalStatus,
    TerminalSwitchShellRequest, TerminalWriteRequest, VibexError,
};
use vibex_terminal::{TerminalManager, TerminalRawOutputChunk, TerminalRawSnapshot};

/// Failure reported by a [`TerminalTransport`] operation.
///
/// Both authorities speak through this shape: the in-process manager's
/// [`VibexError`] and the backend facade's [`BackendError`] carry the same
/// domain code and message, and the surface renders the message it already
/// rendered for the local path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalTransportError {
    pub code: String,
    pub message: String,
}

impl TerminalTransportError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

impl From<VibexError> for TerminalTransportError {
    fn from(error: VibexError) -> Self {
        Self {
            code: error.code,
            message: error.message,
        }
    }
}

impl From<BackendError> for TerminalTransportError {
    fn from(error: BackendError) -> Self {
        Self {
            code: error.code,
            message: error.message,
        }
    }
}

pub type TerminalTransportResult<T> = Result<T, TerminalTransportError>;

pub type TerminalTransportFuture<'a, T> =
    Pin<Box<dyn Future<Output = TerminalTransportResult<T>> + Send + 'a>>;

/// Operations the desktop terminal surface needs from whichever authority owns
/// the PTY.
///
/// Every method is asynchronous because a paired runtime answers over the
/// remote connection. The local transport resolves without awaiting, so the
/// surface's existing synchronous transitions stay synchronous when the
/// in-process manager owns the terminal.
pub trait TerminalTransport: Send + Sync + 'static {
    /// Whether this transport talks to a remote runtime over a network link.
    fn is_remote(&self) -> bool {
        false
    }

    /// Starts a terminal inside `workspace_root`.
    fn create_terminal(
        &self,
        workspace_root: &Path,
        request: TerminalCreateRequest,
    ) -> TerminalTransportFuture<'_, TerminalSession>;

    /// Re-attaches a persisted session, restarting it when the authority no
    /// longer holds the PTY.
    fn restore_terminal(
        &self,
        workspace_root: &Path,
        session: TerminalSession,
    ) -> TerminalTransportFuture<'_, TerminalSession>;

    /// Replaces the session's shell without creating a second terminal domain
    /// where the authority supports it.
    fn switch_shell(
        &self,
        request: TerminalSwitchShellRequest,
    ) -> TerminalTransportFuture<'_, TerminalSession>;

    fn write_bytes(
        &self,
        terminal_id: &TerminalId,
        bytes: &[u8],
    ) -> TerminalTransportFuture<'_, ()>;

    fn resize_terminal(
        &self,
        request: &TerminalResizeRequest,
    ) -> TerminalTransportFuture<'_, TerminalSession>;

    /// Stops the terminal and returns its final session.
    fn close_terminal(
        &self,
        terminal_id: &TerminalId,
    ) -> TerminalTransportFuture<'_, TerminalSession>;

    /// Returns the session plus the raw output observed after `next_sequence`.
    ///
    /// The snapshot is the parser's contract: chunk sequences are contiguous,
    /// `retained_bytes` matches the returned chunks, and `next_sequence` is the
    /// cursor that follows them. A gap between `next_sequence` and the first
    /// returned chunk tells the parser to rebuild, exactly as it does for the
    /// in-process ring.
    fn poll_terminal(
        &self,
        terminal_id: &TerminalId,
        next_sequence: i64,
    ) -> TerminalTransportFuture<'_, TerminalRawSnapshot>;
}

/// Terminal transport backed by the in-process [`TerminalManager`].
#[derive(Clone)]
pub struct LocalTerminalTransport {
    manager: TerminalManager,
}

impl LocalTerminalTransport {
    pub fn new(manager: TerminalManager) -> Self {
        Self { manager }
    }

    /// Creates a terminal without awaiting.
    ///
    /// `TerminalSurface::new` must know its initial session before it can build
    /// the widget, and the in-process manager answers without awaiting.
    pub fn create_now(
        &self,
        workspace_root: &Path,
        request: TerminalCreateRequest,
    ) -> TerminalTransportResult<TerminalSession> {
        self.manager
            .create(workspace_root, request)
            .map_err(Into::into)
    }
}

impl TerminalTransport for LocalTerminalTransport {
    fn create_terminal(
        &self,
        workspace_root: &Path,
        request: TerminalCreateRequest,
    ) -> TerminalTransportFuture<'_, TerminalSession> {
        let manager = self.manager.clone();
        let workspace_root = workspace_root.to_path_buf();
        Box::pin(async move { manager.create(&workspace_root, request).map_err(Into::into) })
    }

    fn restore_terminal(
        &self,
        workspace_root: &Path,
        session: TerminalSession,
    ) -> TerminalTransportFuture<'_, TerminalSession> {
        let manager = self.manager.clone();
        let workspace_root = workspace_root.to_path_buf();
        Box::pin(async move {
            manager
                .restore(&workspace_root, session)
                .map_err(Into::into)
        })
    }

    fn switch_shell(
        &self,
        request: TerminalSwitchShellRequest,
    ) -> TerminalTransportFuture<'_, TerminalSession> {
        let manager = self.manager.clone();
        Box::pin(async move { manager.switch_shell(&request).map_err(Into::into) })
    }

    fn write_bytes(
        &self,
        terminal_id: &TerminalId,
        bytes: &[u8],
    ) -> TerminalTransportFuture<'_, ()> {
        let manager = self.manager.clone();
        let terminal_id = terminal_id.clone();
        let bytes = bytes.to_vec();
        Box::pin(async move {
            manager
                .write_bytes(&terminal_id, &bytes)
                .map_err(Into::into)
        })
    }

    fn resize_terminal(
        &self,
        request: &TerminalResizeRequest,
    ) -> TerminalTransportFuture<'_, TerminalSession> {
        let manager = self.manager.clone();
        let request = request.clone();
        Box::pin(async move { manager.resize(&request).map_err(Into::into) })
    }

    fn close_terminal(
        &self,
        terminal_id: &TerminalId,
    ) -> TerminalTransportFuture<'_, TerminalSession> {
        let manager = self.manager.clone();
        let terminal_id = terminal_id.clone();
        Box::pin(async move { manager.kill(&terminal_id).map_err(Into::into) })
    }

    fn poll_terminal(
        &self,
        terminal_id: &TerminalId,
        next_sequence: i64,
    ) -> TerminalTransportFuture<'_, TerminalRawSnapshot> {
        let manager = self.manager.clone();
        let terminal_id = terminal_id.clone();
        Box::pin(async move {
            manager
                .raw_snapshot_from(&terminal_id, next_sequence)
                .map_err(Into::into)
        })
    }
}

/// Remote frames buffered per terminal before the oldest are dropped.
///
/// The budget matches the in-process raw observation ring so the remote parser
/// rebuilds under the same pressure as the native one.
const REMOTE_TERMINAL_BUFFER_BYTES: usize = TERMINAL_RAW_BUFFER_BYTES;

/// Delay before re-attaching a frame stream that ended while the authority
/// still reports the terminal as running.
const REMOTE_TERMINAL_REATTACH_DELAY: Duration = Duration::from_millis(1_000);

/// Polls `future` with `handle`'s Tokio runtime context installed.
///
/// `TerminalSurface` drives `TerminalTransport` from GPUI's foreground (`main`
/// thread) and background executors, neither of which carries a Tokio reactor.
/// Entering the desktop's `gpui_tokio` handle for each poll lets Remote v2 RPC
/// timeouts and I/O register cleanly on that runtime without panicking with
/// "there is no reactor running".
fn runtime_context<F: Future>(handle: Handle, future: F) -> RuntimeContext<F> {
    RuntimeContext {
        handle,
        future: Box::pin(future),
    }
}

struct RuntimeContext<F> {
    handle: Handle,
    future: Pin<Box<F>>,
}

impl<F: Future> Future for RuntimeContext<F> {
    type Output = F::Output;

    fn poll(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        let _entered = this.handle.enter();
        this.future.as_mut().poll(cx)
    }
}

/// Cancels a spawned Tokio pump task when the owning [`RemoteTerminal`] is
/// closed or replaced.
struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Terminal transport backed by a paired runtime's [`TerminalBackend`].
///
/// The backend delivers output as a frame subscription, while the surface polls
/// a cursor. Each terminal therefore gets a Tokio pump task that buffers
/// whatever the subscription delivers, so a poll only drains frames the parser
/// has not seen and never waits on a quiet terminal.
pub struct RemoteTerminalTransport {
    backend: Arc<dyn TerminalBackend>,
    runtime: Handle,
    terminals: Arc<Mutex<BTreeMap<String, Arc<RemoteTerminal>>>>,
    input_queues: Arc<Mutex<BTreeMap<String, RemoteTerminalInputSender>>>,
}

type RemoteTerminalInputItem = (
    String,
    tokio::sync::oneshot::Sender<TerminalTransportResult<()>>,
);
type RemoteTerminalInputSender = tokio::sync::mpsc::UnboundedSender<RemoteTerminalInputItem>;

/// Micro-batch window used to coalesce rapid keystrokes while a write is about
/// to leave for a remote terminal, eliminating per-character RPC storms and
/// out-of-order writes under network jitter.
const REMOTE_TERMINAL_INPUT_COALESCE_WINDOW: Duration = Duration::from_millis(2);
const REMOTE_TERMINAL_INPUT_MAX_BATCH_BYTES: usize = 64 * 1024;

impl RemoteTerminalTransport {
    pub fn new(backend: Arc<dyn TerminalBackend>, runtime: Handle) -> Self {
        Self {
            backend,
            runtime,
            terminals: Arc::new(Mutex::new(BTreeMap::new())),
            input_queues: Arc::new(Mutex::new(BTreeMap::new())),
        }
    }

    fn enqueue_coalesced_write(
        &self,
        terminal_id: &TerminalId,
        mut data: String,
    ) -> tokio::sync::oneshot::Receiver<TerminalTransportResult<()>> {
        let key = terminal_id.as_str().to_string();
        let mut queues = lock_unpoisoned(&self.input_queues);
        if let Some(existing) = queues.get(&key)
            && !existing.is_closed()
        {
            let (tx, rx) = tokio::sync::oneshot::channel();
            match existing.send((data, tx)) {
                Ok(()) => return rx,
                Err(err) => {
                    data = err.0.0;
                }
            }
        }
        let (item_tx, mut item_rx) =
            tokio::sync::mpsc::unbounded_channel::<RemoteTerminalInputItem>();
        let (tx, rx) = tokio::sync::oneshot::channel();
        let _ = item_tx.send((data, tx));
        queues.insert(key, item_tx);
        drop(queues);

        let backend = self.backend.clone();
        let tid = terminal_id.clone();
        self.runtime.spawn(async move {
            while let Some((first_chunk, first_waiter)) = item_rx.recv().await {
                let mut merged = first_chunk;
                let mut waiters = vec![first_waiter];
                // Briefly yield / coalesce any keystrokes typed in the same burst.
                if merged.len() < REMOTE_TERMINAL_INPUT_MAX_BATCH_BYTES {
                    tokio::time::sleep(REMOTE_TERMINAL_INPUT_COALESCE_WINDOW).await;
                    while merged.len() < REMOTE_TERMINAL_INPUT_MAX_BATCH_BYTES {
                        match item_rx.try_recv() {
                            Ok((chunk, waiter)) => {
                                merged.push_str(&chunk);
                                waiters.push(waiter);
                            }
                            Err(_) => break,
                        }
                    }
                }
                let result: TerminalTransportResult<()> = backend
                    .write_terminal(MutationRequest::new(TerminalWriteRequest {
                        terminal_id: tid.clone(),
                        data: merged,
                    }))
                    .await
                    .map_err(Into::into);
                for waiter in waiters {
                    let _ = waiter.send(result.clone());
                }
            }
        });
        rx
    }

    fn run<'a, T: 'a>(
        &'a self,
        future: impl Future<Output = T> + 'a,
    ) -> impl Future<Output = T> + 'a {
        runtime_context(self.runtime.clone(), future)
    }
}

impl TerminalTransport for RemoteTerminalTransport {
    fn is_remote(&self) -> bool {
        true
    }

    fn create_terminal(
        &self,
        _workspace_root: &Path,
        request: TerminalCreateRequest,
    ) -> TerminalTransportFuture<'_, TerminalSession> {
        let backend = self.backend.clone();
        let terminals = self.terminals.clone();
        Box::pin(self.run(async move {
            let session = backend
                .create_terminal(MutationRequest::new(request))
                .await?;
            lock_unpoisoned(&terminals).insert(
                session.id.as_str().to_string(),
                Arc::new(RemoteTerminal::new(session.clone())),
            );
            Ok(session)
        }))
    }

    fn restore_terminal(
        &self,
        _workspace_root: &Path,
        session: TerminalSession,
    ) -> TerminalTransportFuture<'_, TerminalSession> {
        let backend = self.backend.clone();
        let terminals = self.terminals.clone();
        Box::pin(self.run(async move {
            let requested_id = session.id.clone();
            let restored = match backend.terminal_snapshot(requested_id.clone()).await {
                Ok(snapshot) if snapshot.session.status == TerminalStatus::Running => {
                    snapshot.session
                }
                // A closed or missing terminal leaves the authority's active
                // set, so a restart re-creates it from the persisted parameters.
                // Transient transport errors propagate rather than spawning
                // duplicate terminals on the remote host.
                Ok(_) => {
                    backend
                        .create_terminal(MutationRequest::new(TerminalCreateRequest {
                            workspace_id: session.workspace_id.clone(),
                            title: Some(session.title.clone()),
                            shell: Some(session.shell.clone()),
                            cwd: Some(session.cwd.clone()),
                            rows: session.rows,
                            cols: session.cols,
                        }))
                        .await?
                }
                Err(error) if error.code == "terminal_not_found" => {
                    backend
                        .create_terminal(MutationRequest::new(TerminalCreateRequest {
                            workspace_id: session.workspace_id.clone(),
                            title: Some(session.title.clone()),
                            shell: Some(session.shell.clone()),
                            cwd: Some(session.cwd.clone()),
                            rows: session.rows,
                            cols: session.cols,
                        }))
                        .await?
                }
                Err(error) => return Err(error.into()),
            };
            let mut terminals = lock_unpoisoned(&terminals);
            terminals.remove(requested_id.as_str());
            terminals.insert(
                restored.id.as_str().to_string(),
                Arc::new(RemoteTerminal::new(restored.clone())),
            );
            drop(terminals);
            Ok(restored)
        }))
    }

    fn switch_shell(
        &self,
        request: TerminalSwitchShellRequest,
    ) -> TerminalTransportFuture<'_, TerminalSession> {
        let backend = self.backend.clone();
        let terminals = self.terminals.clone();
        let input_queues = self.input_queues.clone();
        Box::pin(self.run(async move {
            match backend
                .switch_shell(MutationRequest::new(request.clone()))
                .await
            {
                Ok(session) => {
                    if let Some(terminal) = lock_unpoisoned(&terminals)
                        .get(session.id.as_str())
                        .cloned()
                    {
                        terminal.set_session(session.clone());
                    } else {
                        lock_unpoisoned(&terminals).insert(
                            session.id.as_str().to_string(),
                            Arc::new(RemoteTerminal::new(session.clone())),
                        );
                    }
                    return Ok(session);
                }
                Err(err)
                    if err.kind == BackendErrorKind::Unsupported
                        || err.code == "remote_unsupported_operation"
                        || err.code == "remote_invalid_envelope" => {}
                Err(err) => return Err(err.into()),
            }

            let cached = lock_unpoisoned(&terminals)
                .get(request.terminal_id.as_str())
                .cloned();
            let previous = match cached {
                Some(terminal) => terminal.session().ok_or_else(missing_session_error)?,
                None => {
                    backend
                        .terminal_snapshot(request.terminal_id.clone())
                        .await?
                        .session
                }
            };
            // Fallback for older servers without `TerminalSwitchShell`: create
            // a successor session and retire the previous one.
            let session = backend
                .create_terminal(MutationRequest::new(TerminalCreateRequest {
                    workspace_id: previous.workspace_id.clone(),
                    title: Some(previous.title.clone()),
                    shell: Some(request.shell),
                    cwd: Some(previous.cwd.clone()),
                    rows: previous.rows,
                    cols: previous.cols,
                }))
                .await?;
            let _ = backend
                .close_terminal(MutationRequest::new(previous.id.clone()))
                .await;
            lock_unpoisoned(&input_queues).remove(previous.id.as_str());
            let mut terminals = lock_unpoisoned(&terminals);
            terminals.remove(previous.id.as_str());
            terminals.insert(
                session.id.as_str().to_string(),
                Arc::new(RemoteTerminal::new(session.clone())),
            );
            drop(terminals);
            Ok(session)
        }))
    }

    fn write_bytes(
        &self,
        terminal_id: &TerminalId,
        bytes: &[u8],
    ) -> TerminalTransportFuture<'_, ()> {
        // The remote write contract carries text; every byte the surface
        // produces (text, key, mouse and paste encodings) is UTF-8.
        let Ok(data) = std::str::from_utf8(bytes) else {
            return Box::pin(async move {
                Err(TerminalTransportError::new(
                    "terminal_input_not_utf8",
                    "terminal input must use the UTF-8 control contract",
                ))
            });
        };
        let rx = self.enqueue_coalesced_write(terminal_id, data.to_string());
        Box::pin(async move {
            rx.await.unwrap_or_else(|_| {
                Err(TerminalTransportError::new(
                    "terminal_write_cancelled",
                    "remote terminal input queue closed before delivery",
                ))
            })
        })
    }

    fn resize_terminal(
        &self,
        request: &TerminalResizeRequest,
    ) -> TerminalTransportFuture<'_, TerminalSession> {
        let backend = self.backend.clone();
        let terminals = self.terminals.clone();
        let terminal_id = request.terminal_id.clone();
        let request = request.clone();
        Box::pin(self.run(async move {
            let session = backend
                .resize_terminal(MutationRequest::new(request))
                .await?;
            if let Some(terminal) = lock_unpoisoned(&terminals)
                .get(terminal_id.as_str())
                .cloned()
            {
                terminal.set_session(session.clone());
            }
            Ok(session)
        }))
    }

    fn close_terminal(
        &self,
        terminal_id: &TerminalId,
    ) -> TerminalTransportFuture<'_, TerminalSession> {
        let backend = self.backend.clone();
        let terminals = self.terminals.clone();
        let input_queues = self.input_queues.clone();
        let terminal_id = terminal_id.clone();
        Box::pin(self.run(async move {
            let session = backend
                .close_terminal(MutationRequest::new(terminal_id.clone()))
                .await?;
            lock_unpoisoned(&input_queues).remove(terminal_id.as_str());
            // Dropping the entry cancels the frame pump with it.
            lock_unpoisoned(&terminals).remove(terminal_id.as_str());
            Ok(session)
        }))
    }

    fn poll_terminal(
        &self,
        terminal_id: &TerminalId,
        next_sequence: i64,
    ) -> TerminalTransportFuture<'_, TerminalRawSnapshot> {
        let backend = self.backend.clone();
        let runtime = self.runtime.clone();
        let terminals = self.terminals.clone();
        let terminal_id = terminal_id.clone();
        Box::pin(self.run(async move {
            let cached = lock_unpoisoned(&terminals)
                .get(terminal_id.as_str())
                .cloned();
            let terminal = match cached {
                Some(terminal) => terminal,
                // A surface may render a session this transport never created,
                // for example one listed from the authority. Read the
                // authoritative session once, then keep polling that entry.
                None => match backend.terminal_snapshot(terminal_id.clone()).await {
                    Ok(snapshot) => {
                        let terminal = Arc::new(RemoteTerminal::new(snapshot.session));
                        lock_unpoisoned(&terminals)
                            .insert(terminal_id.as_str().to_string(), terminal.clone());
                        terminal
                    }
                    Err(error) => {
                        // Only cache permanent refusals; transient disconnects
                        // must not poison the terminal entry once the link recovers.
                        if is_permanent_terminal_error(&error) {
                            let terminal = Arc::new(RemoteTerminal::unavailable(
                                terminal_id.clone(),
                                error.into(),
                            ));
                            lock_unpoisoned(&terminals)
                                .insert(terminal_id.as_str().to_string(), terminal.clone());
                            terminal
                        } else {
                            return Err(error.into());
                        }
                    }
                },
            };
            terminal.ensure_pump(&backend, &runtime, next_sequence)?;
            terminal.poll_snapshot(next_sequence)
        }))
    }
}

fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn is_permanent_terminal_error(error: &BackendError) -> bool {
    error.code == "terminal_not_found"
        || matches!(
            error.kind,
            BackendErrorKind::Permission | BackendErrorKind::Unsupported
        )
}

fn missing_session_error() -> TerminalTransportError {
    TerminalTransportError::new(
        "terminal_session_missing",
        "terminal session is not available",
    )
}

/// One remote terminal: its authoritative session plus the frames its pump has
/// observed but the surface has not polled yet.
struct RemoteTerminal {
    terminal_id: TerminalId,
    state: Mutex<RemoteTerminalState>,
}

struct RemoteTerminalState {
    session: Option<TerminalSession>,
    error: Option<TerminalTransportError>,
    frames: VecDeque<TerminalFrame>,
    retained_bytes: usize,
    dropped_frames: u64,
    pending_reset: bool,
    pump: Option<AbortOnDrop>,
}

impl RemoteTerminal {
    fn new(session: TerminalSession) -> Self {
        Self {
            terminal_id: session.id.clone(),
            state: Mutex::new(RemoteTerminalState {
                session: Some(session),
                error: None,
                frames: VecDeque::new(),
                retained_bytes: 0,
                dropped_frames: 0,
                pending_reset: false,
                pump: None,
            }),
        }
    }

    fn unavailable(terminal_id: TerminalId, error: TerminalTransportError) -> Self {
        Self {
            terminal_id,
            state: Mutex::new(RemoteTerminalState {
                session: None,
                error: Some(error),
                frames: VecDeque::new(),
                retained_bytes: 0,
                dropped_frames: 0,
                pending_reset: false,
                pump: None,
            }),
        }
    }

    fn state(&self) -> MutexGuard<'_, RemoteTerminalState> {
        lock_unpoisoned(&self.state)
    }

    fn session(&self) -> Option<TerminalSession> {
        self.state().session.clone()
    }

    fn set_session(&self, session: TerminalSession) {
        let mut state = self.state();
        state.session = Some(session);
        state.error = None;
    }

    /// Starts the frame pump once. Later polls reuse it so the subscription
    /// keeps its place even while the surface is idle.
    fn ensure_pump(
        self: &Arc<Self>,
        backend: &Arc<dyn TerminalBackend>,
        runtime: &Handle,
        next_sequence: i64,
    ) -> TerminalTransportResult<()> {
        let mut state = self.state();
        if state.pump.is_some() || state.session.is_none() {
            return Ok(());
        }
        let subscription =
            backend.subscribe_terminal(self.terminal_id.clone(), next_sequence.max(1))?;
        let backend = backend.clone();
        let terminal = Arc::downgrade(self);
        state.pump = Some(AbortOnDrop(runtime.spawn(async move {
            let mut subscription = subscription;
            let mut cursor = next_sequence.max(1);
            loop {
                match subscription.next().await {
                    Ok(Some(batch)) => {
                        cursor = if batch.reset_required {
                            batch.next_sequence.max(1)
                        } else {
                            batch.next_sequence.max(cursor)
                        };
                        let Some(terminal) = terminal.upgrade() else {
                            break;
                        };
                        terminal.push_batch(batch);
                    }
                    Ok(None) | Err(_) => {
                        let Some(terminal) = terminal.upgrade() else {
                            break;
                        };
                        // A stream can end because the socket dropped while the
                        // terminal keeps running; only a finished session or
                        // permanent refusal stops the pump for good.
                        if !terminal.refresh_after_stream_end(&backend).await {
                            break;
                        }
                        tokio::time::sleep(REMOTE_TERMINAL_REATTACH_DELAY).await;
                        match backend.subscribe_terminal(terminal.terminal_id.clone(), cursor) {
                            Ok(next) => subscription = next,
                            Err(error) if is_permanent_terminal_error(&error) => {
                                terminal.state().error = Some(error.into());
                                break;
                            }
                            Err(_) => continue,
                        }
                    }
                }
            }
            if let Some(terminal) = terminal.upgrade() {
                terminal.state().pump = None;
            }
        })));
        Ok(())
    }

    /// Refreshes the session once the frame stream ended. Returns whether the
    /// terminal is still running and the pump should re-attach.
    async fn refresh_after_stream_end(&self, backend: &Arc<dyn TerminalBackend>) -> bool {
        match backend.terminal_snapshot(self.terminal_id.clone()).await {
            Ok(snapshot) => {
                let running = snapshot.session.status == TerminalStatus::Running;
                self.set_session(snapshot.session);
                running
            }
            Err(error) => {
                if is_permanent_terminal_error(&error) {
                    let mut state = self.state();
                    state.error = Some(error.into());
                    false
                } else {
                    true
                }
            }
        }
    }

    fn push_batch(&self, batch: TerminalFrameBatch) {
        let mut state = self.state();
        if batch.reset_required {
            state.frames.clear();
            state.retained_bytes = 0;
            state.pending_reset = true;
        }
        state.dropped_frames = state.dropped_frames.max(batch.dropped_frames);
        for frame in batch.frames {
            state.retained_bytes = state.retained_bytes.saturating_add(frame.bytes.len());
            state.frames.push_back(frame);
        }
        while state.retained_bytes > REMOTE_TERMINAL_BUFFER_BYTES && state.frames.len() > 1 {
            if state.drop_front().is_some() {
                state.dropped_frames = state.dropped_frames.saturating_add(1);
            }
        }
    }

    fn poll_snapshot(&self, next_sequence: i64) -> TerminalTransportResult<TerminalRawSnapshot> {
        let mut state = self.state();
        let Some(session) = state.session.clone() else {
            return Err(state.error.clone().unwrap_or_else(missing_session_error));
        };
        let frames = state.drain(next_sequence);
        let next_sequence = frames
            .last()
            .map(|frame| frame.sequence.saturating_add(1))
            .unwrap_or(next_sequence);
        let retained_bytes = frames.iter().map(|frame| frame.bytes.len()).sum();
        let chunks = frames
            .into_iter()
            .map(|frame| TerminalRawOutputChunk {
                sequence: frame.sequence,
                data: frame.bytes,
            })
            .collect();
        Ok(TerminalRawSnapshot {
            session,
            chunks,
            next_sequence,
            retained_bytes,
            dropped_chunks: state.dropped_frames,
        })
    }
}

impl RemoteTerminalState {
    /// Returns the run of frames the parser can consume in one snapshot.
    ///
    /// Frames the parser already consumed are discarded. The run starts at the
    /// first frame the parser has not seen, even when the authority dropped the
    /// frames before it: the parser answers a cursor gap with a rebuild, which
    /// is exactly what the in-process ring makes it do. The run ends at a
    /// discontinuity because a snapshot must carry contiguous sequences; the
    /// frames beyond it are handed over on the next poll, once the parser has
    /// rebuilt to this run's end.
    fn drain(&mut self, next_sequence: i64) -> Vec<TerminalFrame> {
        if next_sequence == i64::MAX {
            return Vec::new();
        }
        if self.pending_reset {
            self.pending_reset = false;
        } else {
            while self
                .frames
                .front()
                .is_some_and(|frame| frame.sequence < next_sequence)
            {
                self.drop_front();
            }
        }
        let mut frames: Vec<TerminalFrame> = Vec::new();
        while let Some(next) = self.frames.front().map(|frame| frame.sequence) {
            if frames
                .last()
                .is_some_and(|previous| next != previous.sequence.saturating_add(1))
            {
                break;
            }
            let Some(frame) = self.drop_front() else {
                break;
            };
            frames.push(frame);
        }
        frames
    }

    fn drop_front(&mut self) -> Option<TerminalFrame> {
        let frame = self.frames.pop_front()?;
        self.retained_bytes = self.retained_bytes.saturating_sub(frame.bytes.len());
        Some(frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        future::Future,
        pin::pin,
        task::{Context, Poll, Waker},
    };
    use vibex_core::WorkspaceId;

    /// Polls a transport future once. The in-process manager answers without
    /// awaiting, so one poll resolves the local contract.
    fn poll_once<F: Future>(future: F) -> Option<F::Output> {
        let waker = Waker::noop();
        let mut context = Context::from_waker(waker);
        let mut future = pin!(future);
        match future.as_mut().poll(&mut context) {
            Poll::Ready(output) => Some(output),
            Poll::Pending => None,
        }
    }

    fn session(terminal_id: TerminalId) -> TerminalSession {
        TerminalSession {
            id: terminal_id,
            workspace_id: WorkspaceId::new(),
            title: "Terminal 1".into(),
            shell: "/bin/sh".into(),
            cwd: "/tmp".into(),
            rows: 24,
            cols: 80,
            status: TerminalStatus::Running,
            created_at_ms: 1,
            updated_at_ms: 1,
            closed_at_ms: None,
        }
    }

    fn batch(
        terminal_id: &TerminalId,
        frames: &[(i64, &[u8])],
        next_sequence: i64,
        dropped_frames: u64,
    ) -> TerminalFrameBatch {
        TerminalFrameBatch {
            terminal_id: terminal_id.clone(),
            frames: frames
                .iter()
                .map(|(sequence, bytes)| TerminalFrame {
                    sequence: *sequence,
                    bytes: bytes.to_vec(),
                })
                .collect(),
            next_sequence,
            dropped_frames,
            reset_required: false,
        }
    }

    #[test]
    fn remote_poll_maps_buffered_frames_onto_the_parser_snapshot() {
        let terminal_id = TerminalId::new();
        let terminal = RemoteTerminal::new(session(terminal_id.clone()));
        terminal.push_batch(batch(&terminal_id, &[(1, b"one"), (2, b"two")], 3, 0));

        let snapshot = terminal.poll_snapshot(1).expect("poll should succeed");
        assert_eq!(snapshot.session.id, terminal_id);
        assert_eq!(snapshot.next_sequence, 3);
        assert_eq!(snapshot.retained_bytes, 6);
        assert_eq!(snapshot.dropped_chunks, 0);
        assert_eq!(
            snapshot
                .chunks
                .iter()
                .map(|chunk| (chunk.sequence, chunk.data.clone()))
                .collect::<Vec<_>>(),
            vec![(1, b"one".to_vec()), (2, b"two".to_vec())]
        );

        let drained = terminal.poll_snapshot(3).expect("poll should succeed");
        assert!(drained.chunks.is_empty());
        assert_eq!(drained.next_sequence, 3);
        assert_eq!(drained.retained_bytes, 0);
    }

    #[test]
    fn remote_poll_splits_at_a_frame_gap_instead_of_mixing_sequences() {
        let terminal_id = TerminalId::new();
        let terminal = RemoteTerminal::new(session(terminal_id.clone()));
        terminal.push_batch(batch(&terminal_id, &[(1, b"one")], 2, 0));
        terminal.push_batch(batch(&terminal_id, &[(4, b"four")], 5, 1));

        let first = terminal.poll_snapshot(1).expect("poll should succeed");
        assert_eq!(first.next_sequence, 2);
        assert_eq!(first.chunks.len(), 1);
        assert_eq!(first.dropped_chunks, 1);

        let second = terminal.poll_snapshot(2).expect("poll should succeed");
        assert_eq!(second.next_sequence, 5);
        assert_eq!(
            second
                .chunks
                .iter()
                .map(|chunk| chunk.sequence)
                .collect::<Vec<_>>(),
            vec![4]
        );
    }

    #[test]
    fn remote_poll_discards_frames_the_parser_already_consumed() {
        let terminal_id = TerminalId::new();
        let terminal = RemoteTerminal::new(session(terminal_id.clone()));
        terminal.push_batch(batch(&terminal_id, &[(1, b"one"), (2, b"two")], 3, 0));

        let snapshot = terminal.poll_snapshot(3).expect("poll should succeed");
        assert!(snapshot.chunks.is_empty());
        assert_eq!(snapshot.retained_bytes, 0);
    }

    #[test]
    fn remote_poll_reports_an_attach_refusal_without_another_round_trip() {
        let terminal = RemoteTerminal::unavailable(
            TerminalId::new(),
            TerminalTransportError::new("terminal_not_found", "terminal session was not found"),
        );

        let error = terminal
            .poll_snapshot(1)
            .expect_err("unavailable terminal should keep reporting its error");
        assert_eq!(error.code, "terminal_not_found");
        assert_eq!(error.message, "terminal session was not found");
    }

    #[test]
    fn remote_poll_preserves_reset_batch_even_when_sequence_restarts_below_cursor() {
        let terminal_id = TerminalId::new();
        let terminal = RemoteTerminal::new(session(terminal_id.clone()));
        terminal.push_batch(batch(&terminal_id, &[(8, b"old")], 9, 0));
        let mut reset_batch = batch(&terminal_id, &[(1, b"fresh"), (2, b"line")], 3, 1);
        reset_batch.reset_required = true;
        terminal.push_batch(reset_batch);

        // Status-only metadata poll (`i64::MAX`) must not discard buffered frames.
        let meta = terminal
            .poll_snapshot(i64::MAX)
            .expect("meta poll should succeed");
        assert!(meta.chunks.is_empty());

        let snapshot = terminal
            .poll_snapshot(10)
            .expect("reset poll should succeed");
        assert_eq!(snapshot.next_sequence, 3);
        assert_eq!(
            snapshot
                .chunks
                .iter()
                .map(|c| (c.sequence, c.data.clone()))
                .collect::<Vec<_>>(),
            vec![(1, b"fresh".to_vec()), (2, b"line".to_vec())]
        );
    }

    #[test]
    fn local_transport_keeps_the_manager_snapshot_error_contract() {
        let transport = LocalTerminalTransport::new(TerminalManager::new());
        let error = poll_once(transport.poll_terminal(&TerminalId::new(), 0))
            .expect("the in-process manager answers without awaiting")
            .expect_err("a non-positive cursor is rejected");
        assert_eq!(error.code, "terminal_raw_sequence_invalid");
        assert_eq!(
            error.message,
            "terminal raw snapshot sequence must be positive"
        );
    }

    /// Drives a future on the calling thread, which — like GPUI's foreground
    /// (`main`) and background executors — has no Tokio context installed.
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

        assert!(
            tokio::runtime::Handle::try_current().is_err(),
            "test must run outside any Tokio runtime"
        );
        let waker = Waker::from(Arc::new(ThreadWaker(std::thread::current())));
        let mut context = Context::from_waker(&waker);
        let mut future = Box::pin(future);
        loop {
            match future.as_mut().poll(&mut context) {
                Poll::Ready(output) => return output,
                Poll::Pending => std::thread::park(),
            }
        }
    }

    struct ReactorRequiringTerminalSubscription {
        terminal_id: TerminalId,
        sent: bool,
    }

    impl vibex_backend::TerminalFrameSubscription for ReactorRequiringTerminalSubscription {
        fn next(&mut self) -> vibex_backend::BackendFuture<'_, Option<TerminalFrameBatch>> {
            let terminal_id = self.terminal_id.clone();
            let already_sent = self.sent;
            self.sent = true;
            Box::pin(async move {
                // Panics with "there is no reactor running" unless polled inside Tokio.
                let _ = tokio::time::timeout(Duration::from_secs(1), async {}).await;
                if already_sent {
                    std::future::pending::<()>().await;
                }
                Ok(Some(batch(&terminal_id, &[(1, b"hello")], 2, 0)))
            })
        }
    }

    struct ReactorRequiringTerminalBackend {
        session: Mutex<TerminalSession>,
    }

    impl TerminalBackend for ReactorRequiringTerminalBackend {
        fn list_terminals(
            &self,
            _workspace_id: WorkspaceId,
        ) -> vibex_backend::BackendFuture<'_, Vec<TerminalSession>> {
            let session = lock_unpoisoned(&self.session).clone();
            Box::pin(async move {
                let _ = tokio::time::timeout(Duration::from_secs(1), async {}).await;
                Ok(vec![session])
            })
        }

        fn create_terminal(
            &self,
            _request: MutationRequest<TerminalCreateRequest>,
        ) -> vibex_backend::BackendFuture<'_, TerminalSession> {
            let session = lock_unpoisoned(&self.session).clone();
            Box::pin(async move {
                let _ = tokio::time::timeout(Duration::from_secs(1), async {}).await;
                Ok(session)
            })
        }

        fn terminal_snapshot(
            &self,
            _terminal_id: TerminalId,
        ) -> vibex_backend::BackendFuture<'_, vibex_core::TerminalSnapshot> {
            let session = lock_unpoisoned(&self.session).clone();
            Box::pin(async move {
                let _ = tokio::time::timeout(Duration::from_secs(1), async {}).await;
                Ok(vibex_core::TerminalSnapshot {
                    session,
                    chunks: Vec::new(),
                    next_sequence: 1,
                })
            })
        }

        fn subscribe_terminal(
            &self,
            terminal_id: TerminalId,
            _next_sequence: i64,
        ) -> vibex_backend::BackendResult<Box<dyn vibex_backend::TerminalFrameSubscription>>
        {
            Ok(Box::new(ReactorRequiringTerminalSubscription {
                terminal_id,
                sent: false,
            }))
        }

        fn write_terminal(
            &self,
            _request: MutationRequest<TerminalWriteRequest>,
        ) -> vibex_backend::BackendFuture<'_, ()> {
            Box::pin(async move {
                let _ = tokio::time::timeout(Duration::from_secs(1), async {}).await;
                Ok(())
            })
        }

        fn resize_terminal(
            &self,
            request: MutationRequest<TerminalResizeRequest>,
        ) -> vibex_backend::BackendFuture<'_, TerminalSession> {
            let mut session = lock_unpoisoned(&self.session).clone();
            session.rows = request.payload.rows;
            session.cols = request.payload.cols;
            Box::pin(async move {
                let _ = tokio::time::timeout(Duration::from_secs(1), async {}).await;
                Ok(session)
            })
        }

        fn close_terminal(
            &self,
            _request: MutationRequest<TerminalId>,
        ) -> vibex_backend::BackendFuture<'_, TerminalSession> {
            let mut session = lock_unpoisoned(&self.session).clone();
            session.status = TerminalStatus::Killed;
            Box::pin(async move {
                let _ = tokio::time::timeout(Duration::from_secs(1), async {}).await;
                Ok(session)
            })
        }
    }

    #[test]
    fn remote_terminal_transport_enters_tokio_runtime_when_polled_from_a_foreign_executor() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("test tokio runtime");
        let terminal_id = TerminalId::new();
        let initial = session(terminal_id.clone());
        let backend: Arc<dyn TerminalBackend> = Arc::new(ReactorRequiringTerminalBackend {
            session: Mutex::new(initial.clone()),
        });
        let transport = RemoteTerminalTransport::new(backend, runtime.handle().clone());

        drive_outside_tokio(async {
            let resized = transport
                .resize_terminal(&TerminalResizeRequest {
                    terminal_id: terminal_id.clone(),
                    rows: 40,
                    cols: 120,
                })
                .await
                .expect("resize should enter the tokio runtime");
            assert_eq!((resized.rows, resized.cols), (40, 120));

            transport
                .write_bytes(&terminal_id, b"ls\n")
                .await
                .expect("write should enter the tokio runtime");

            // First poll fetches the snapshot and spawns the Tokio pump; the
            // pump may deliver the initial frame batch before or after that
            // first poll drains the buffer, so retain any chunks returned right
            // away and otherwise wait briefly for the pump to deliver them.
            let first = transport
                .poll_terminal(&terminal_id, 1)
                .await
                .expect("poll should enter the tokio runtime");
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            let mut observed = first.chunks;
            while observed.is_empty() && std::time::Instant::now() < deadline {
                let polled = transport
                    .poll_terminal(&terminal_id, 1)
                    .await
                    .expect("subsequent poll should succeed");
                if !polled.chunks.is_empty() {
                    observed = polled.chunks;
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            assert_eq!(observed.len(), 1);
            assert_eq!(observed[0].data, b"hello");

            let closed = transport
                .close_terminal(&terminal_id)
                .await
                .expect("close should enter the tokio runtime");
            assert_eq!(closed.status, TerminalStatus::Killed);
        });
        runtime.shutdown_background();
    }

    #[test]
    fn remote_terminal_transport_coalesces_burst_writes_and_handles_switch_shell() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        struct RecordingTerminalBackend {
            session: Mutex<TerminalSession>,
            writes: Arc<Mutex<Vec<String>>>,
            supports_switch_shell: Arc<AtomicBool>,
            create_count: Arc<AtomicUsize>,
            close_count: Arc<AtomicUsize>,
        }

        impl TerminalBackend for RecordingTerminalBackend {
            fn list_terminals(
                &self,
                _workspace_id: WorkspaceId,
            ) -> vibex_backend::BackendFuture<'_, Vec<TerminalSession>> {
                let s = lock_unpoisoned(&self.session).clone();
                Box::pin(async move { Ok(vec![s]) })
            }

            fn create_terminal(
                &self,
                request: MutationRequest<TerminalCreateRequest>,
            ) -> vibex_backend::BackendFuture<'_, TerminalSession> {
                self.create_count.fetch_add(1, Ordering::SeqCst);
                let mut next = lock_unpoisoned(&self.session).clone();
                next.id = TerminalId::new();
                if let Some(shell) = request.payload.shell {
                    next.shell = shell;
                }
                *lock_unpoisoned(&self.session) = next.clone();
                Box::pin(async move { Ok(next) })
            }

            fn terminal_snapshot(
                &self,
                _terminal_id: TerminalId,
            ) -> vibex_backend::BackendFuture<'_, vibex_core::TerminalSnapshot> {
                let s = lock_unpoisoned(&self.session).clone();
                Box::pin(async move {
                    Ok(vibex_core::TerminalSnapshot {
                        session: s,
                        chunks: Vec::new(),
                        next_sequence: 1,
                    })
                })
            }

            fn subscribe_terminal(
                &self,
                terminal_id: TerminalId,
                _next_sequence: i64,
            ) -> vibex_backend::BackendResult<Box<dyn vibex_backend::TerminalFrameSubscription>>
            {
                Ok(Box::new(ReactorRequiringTerminalSubscription {
                    terminal_id,
                    sent: true,
                }))
            }

            fn write_terminal(
                &self,
                request: MutationRequest<TerminalWriteRequest>,
            ) -> vibex_backend::BackendFuture<'_, ()> {
                let writes = self.writes.clone();
                Box::pin(async move {
                    writes.lock().unwrap().push(request.payload.data);
                    Ok(())
                })
            }

            fn resize_terminal(
                &self,
                _request: MutationRequest<TerminalResizeRequest>,
            ) -> vibex_backend::BackendFuture<'_, TerminalSession> {
                let s = lock_unpoisoned(&self.session).clone();
                Box::pin(async move { Ok(s) })
            }

            fn close_terminal(
                &self,
                _request: MutationRequest<TerminalId>,
            ) -> vibex_backend::BackendFuture<'_, TerminalSession> {
                self.close_count.fetch_add(1, Ordering::SeqCst);
                let mut s = lock_unpoisoned(&self.session).clone();
                s.status = TerminalStatus::Killed;
                Box::pin(async move { Ok(s) })
            }

            fn switch_shell(
                &self,
                request: MutationRequest<TerminalSwitchShellRequest>,
            ) -> vibex_backend::BackendFuture<'_, TerminalSession> {
                if !self.supports_switch_shell.load(Ordering::SeqCst) {
                    return Box::pin(async {
                        Err(BackendError::unsupported(
                            "terminal_switch_shell_unavailable",
                            "unsupported",
                        ))
                    });
                }
                let mut s = lock_unpoisoned(&self.session).clone();
                s.shell = request.payload.shell;
                *lock_unpoisoned(&self.session) = s.clone();
                Box::pin(async move { Ok(s) })
            }
        }

        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("test tokio runtime");
        let tid = TerminalId::new();
        let writes = Arc::new(Mutex::new(Vec::new()));
        let supports_switch_shell = Arc::new(AtomicBool::new(true));
        let create_count = Arc::new(AtomicUsize::new(0));
        let close_count = Arc::new(AtomicUsize::new(0));
        let backend: Arc<dyn TerminalBackend> = Arc::new(RecordingTerminalBackend {
            session: Mutex::new(session(tid.clone())),
            writes: writes.clone(),
            supports_switch_shell: supports_switch_shell.clone(),
            create_count: create_count.clone(),
            close_count: close_count.clone(),
        });
        let transport = RemoteTerminalTransport::new(backend, runtime.handle().clone());
        assert!(transport.is_remote());

        runtime.block_on(async {
            // Burst of 6 single-token writes must coalesce in exact FIFO order.
            let chunks = ["e", "c", "h", "o", " ", "ok\n"];
            let rxs: Vec<_> = chunks
                .iter()
                .map(|c| transport.enqueue_coalesced_write(&tid, (*c).to_string()))
                .collect();
            for rx in rxs {
                rx.await.expect("oneshot").expect("write ok");
            }
            let recorded = writes.lock().unwrap().clone();
            assert_eq!(recorded.concat(), "echo ok\n");
            assert!(
                recorded.len() < chunks.len(),
                "burst writes should coalesce into fewer RPCs, got {recorded:?}"
            );

            // 1. In-place shell switch when server supports `TerminalSwitchShell`.
            let switched = transport
                .switch_shell(TerminalSwitchShellRequest {
                    terminal_id: tid.clone(),
                    shell: "/bin/zsh".to_string(),
                })
                .await
                .expect("in-place switch_shell");
            assert_eq!(switched.id, tid);
            assert_eq!(switched.shell, "/bin/zsh");
            assert_eq!(create_count.load(Ordering::SeqCst), 0);
            assert_eq!(close_count.load(Ordering::SeqCst), 0);

            // 2. Fallback to create+close for older servers returning Unsupported.
            supports_switch_shell.store(false, Ordering::SeqCst);
            let fallback = transport
                .switch_shell(TerminalSwitchShellRequest {
                    terminal_id: tid.clone(),
                    shell: "/bin/bash".to_string(),
                })
                .await
                .expect("fallback switch_shell");
            assert_ne!(fallback.id, tid);
            assert_eq!(fallback.shell, "/bin/bash");
            assert_eq!(create_count.load(Ordering::SeqCst), 1);
            assert_eq!(close_count.load(Ordering::SeqCst), 1);
        });
        runtime.shutdown_background();
    }
}
