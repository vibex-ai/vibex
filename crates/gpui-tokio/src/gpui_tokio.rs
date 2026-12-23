//! Tokio runtime bridge for GPUI.
//!
//! Vendored verbatim from Zed's `gpui_tokio` crate
//! (<https://github.com/zed-industries/zed>, Apache-2.0) because no
//! `gpui-pre-tokio` package is published on crates.io. Only the dependency
//! coordinates changed; the API is unchanged.

use std::future::Future;

use gpui::{App, AppContext, Global, ReadGlobal, Task};
use gpui_util::defer;

pub use tokio::task::JoinError;

/// Worker threads the shared Tokio runtime starts with.
///
/// Upstream uses two to keep the footprint small, but the desktop runtime runs
/// SQLite writes, `git` subprocesses and filesystem walks directly on these
/// workers. Two of them meant one slow `git status` plus one fsync stalled the
/// event bridge and the UI signal pump behind them, and the backlog then
/// arrived as a burst. Scale with the machine instead, capped so a large host
/// does not spawn an idle army.
fn worker_thread_count() -> usize {
    std::thread::available_parallelism()
        .map(|parallelism| parallelism.get())
        .unwrap_or(4)
        .clamp(2, 8)
}

/// Worker thread stack size for the shared Tokio runtime.
///
/// Tokio defaults worker and blocking threads to 2 MiB, which is four times
/// smaller than Linux's 8 MiB main-thread stack and leaves too little margin
/// in unoptimized debug builds hosting `DesktopRuntime`, Relay/Remote RPC
/// dispatch, Bot execution, Operator tools, and TLS handshakes. Virtual stack
/// pages are demand-paged by the OS, so 8 MiB avoids stack overflows without
/// committing extra resident memory unless touched.
const WORKER_THREAD_STACK_SIZE_BYTES: usize = 8 * 1024 * 1024;

/// Initializes the Tokio wrapper using a new Tokio runtime sized to the host.
///
/// If you need more threads (or access to the runtime outside of GPUI), you can create the runtime
/// yourself and pass a Handle to `init_from_handle`.
pub fn init(cx: &mut App) {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(worker_thread_count())
        .thread_stack_size(WORKER_THREAD_STACK_SIZE_BYTES)
        .enable_all()
        .build()
        .expect("Failed to initialize Tokio");

    let handle = runtime.handle().clone();
    cx.set_global(GlobalTokio {
        owned_runtime: Some(runtime),
        handle,
    });
}

/// Initializes the Tokio wrapper using a Tokio runtime handle.
pub fn init_from_handle(cx: &mut App, handle: tokio::runtime::Handle) {
    cx.set_global(GlobalTokio {
        owned_runtime: None,
        handle,
    });
}

struct GlobalTokio {
    owned_runtime: Option<tokio::runtime::Runtime>,
    handle: tokio::runtime::Handle,
}

impl Global for GlobalTokio {}

impl Drop for GlobalTokio {
    fn drop(&mut self) {
        if let Some(runtime) = self.owned_runtime.take() {
            runtime.shutdown_background();
        }
    }
}

pub struct Tokio {}

impl Tokio {
    /// Spawns the given future on Tokio's thread pool, and returns it via a GPUI task
    /// Note that the Tokio task will be cancelled if the GPUI task is dropped
    pub fn spawn<C, Fut, R>(cx: &C, f: Fut) -> Task<Result<R, JoinError>>
    where
        C: AppContext,
        Fut: Future<Output = R> + Send + 'static,
        R: Send + 'static,
    {
        cx.read_global(|tokio: &GlobalTokio, cx| {
            let join_handle = tokio.handle.spawn(f);
            let abort_handle = join_handle.abort_handle();
            let cancel = defer(move || {
                abort_handle.abort();
            });
            cx.background_spawn(async move {
                let result = join_handle.await;
                drop(cancel);
                result
            })
        })
    }

    /// Spawns the given future on Tokio's thread pool, and returns it via a GPUI task
    /// Note that the Tokio task will be cancelled if the GPUI task is dropped
    pub fn spawn_result<C, Fut, R>(cx: &C, f: Fut) -> Task<anyhow::Result<R>>
    where
        C: AppContext,
        Fut: Future<Output = anyhow::Result<R>> + Send + 'static,
        R: Send + 'static,
    {
        cx.read_global(|tokio: &GlobalTokio, cx| {
            let join_handle = tokio.handle.spawn(f);
            let abort_handle = join_handle.abort_handle();
            let cancel = defer(move || {
                abort_handle.abort();
            });
            cx.background_spawn(async move {
                let result = join_handle.await?;
                drop(cancel);
                result
            })
        })
    }

    pub fn handle(cx: &App) -> tokio::runtime::Handle {
        GlobalTokio::global(cx).handle.clone()
    }

    /// Whether [`init`] or [`init_from_handle`] has run.
    ///
    /// [`Tokio::spawn`] panics without a global, which is the right answer for
    /// startup code that must have one. A UI path that merely *wants* a runtime
    /// — a local preview server, say — checks this first and degrades instead
    /// of taking the window down.
    pub fn initialized(cx: &App) -> bool {
        cx.has_global::<GlobalTokio>()
    }
}

#[cfg(test)]
mod tests {
    use super::WORKER_THREAD_STACK_SIZE_BYTES;

    #[test]
    fn worker_thread_stack_size_exceeds_default_two_mib_ceiling() {
        const {
            assert!(WORKER_THREAD_STACK_SIZE_BYTES >= 8 * 1024 * 1024);
        }
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_stack_size(WORKER_THREAD_STACK_SIZE_BYTES)
            .enable_all()
            .build()
            .expect("Tokio runtime with 8 MiB worker stack should build");
        let answer = runtime.block_on(async {
            tokio::spawn(async { 42usize })
                .await
                .expect("worker task should complete")
        });
        assert_eq!(answer, 42);
    }
}
