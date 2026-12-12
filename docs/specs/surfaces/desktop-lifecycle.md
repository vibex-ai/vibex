# Desktop Lifecycle & Platform Integration

This specification covers native file-dialog backend isolation, desktop runtime
startup and shutdown ownership, single-instance launch activation, system-tray
background persistence, and executor boundaries for `apps/desktop`.

## Native File Dialog Backend Isolation

### Scope / Trigger

- Trigger: GPUI adds or changes a native file/directory chooser or the Linux
  tray stack.

### Signatures

```toml
# GPUI uses a distinct rfd release so Cargo cannot merge its Portal features
# with GTK3 features pulled in by any other workspace consumer.
rfd = { version = "0.17.2", default-features = false,
        features = ["wayland", "xdg-portal"] }
```

### Contracts

- The default GPUI Linux binary uses XDG Desktop Portal and must not link GTK or
  WebKit solely for file dialogs. GTK is permitted only for the Linux
  AppIndicator system-tray integration; WebKit remains excluded from the default
  build.
- Any second consumer needing mutually exclusive `rfd` backend features must pin
  a different `rfd` release; Cargo cannot merge conflicting feature sets.
- GPUI awaits `AsyncFileDialog` through its existing async task boundary; the
  dialog backend must not require a Tokio reactor on arbitrary GPUI worker
  threads.

### Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| One `rfd` version has both `gtk3` and `xdg-portal` | Workspace build fails; split versions instead of weakening either backend. |
| GPUI release contains GTK-backed file-dialog code or links WebKit | Fail the default package gate. A GTK dependency attributable only to AppIndicator tray support is expected. |
| Portal dialog panics with "no reactor running" | Use the `rfd` backend/version whose executor is independent of GPUI worker-thread Tokio context. |

### Good / Base / Bad Cases

- Good: GPUI uses `rfd 0.17.x` Portal while any other consumer pins its own GTK3
  release.
- Base: each app builds independently and
  `cargo check --workspace --all-targets --locked` also succeeds.
- Bad: two consumers share one `rfd` version with conflicting features.

### Tests Required

- `cargo check --workspace --all-targets --locked`.
- `pnpm check:licenses` and the release packaging smoke after dependency
  changes.

### Wrong vs Correct

#### Wrong

```toml
rfd = { version = "0.16", features = ["xdg-portal"] }
# Another workspace consumer transitively enables rfd 0.16/gtk3 in the same graph.
```

#### Correct

```toml
rfd = { version = "0.17.2", default-features = false,
        features = ["wayland", "xdg-portal"] }
```

## GPUI Foundation Lifecycle

### Scope / Trigger

- Trigger: the production GPUI workbench starts the shared desktop runtime,
  persists desktop UI state, handles single-instance hand-off, or handles window
  close and application quit.
- Applies across Linux, macOS, and Windows desktop builds; each platform's
  close, tray/Dock reopen, and packaging rules must be verified on its own
  target checks.

### Signatures

```text
DesktopRuntime::start(DesktopRuntimeConfig::preview_default())
App::on_app_quit -> flush DesktopUiStateV1 -> await DesktopRuntime::shutdown

Lifecycle markers are bounded diagnostics only:
vibex-foundation: ui-state-flushed
vibex-foundation: runtime-stopped
```

### Contracts

- Linux title-bar/window close callbacks must not call `cx.quit()`: GPUI's X11
  close path can re-enter window removal and panic. The General settings page
  exposes the close behaviour as a two-way choice
  (`DesktopBehaviorUiState::close_behavior`: `run_in_background` or `quit`), not
  as a switch whose polarity the reader has to infer; `run_in_background` is the
  shipped default. When the window is closed in the background behaviour, the
  tray global retains the existing workbench entity under `QuitMode::Explicit`
  while the application has zero windows; this must not rely on
  `WindowOptions::show` because GPUI's Linux backend maps every newly created
  window. Restoring creates one visible window and must recover from a stale
  tracked window handle. In the `quit` behaviour, the callback switches to
  `LastWindowClosed` and lets window removal initiate application quit. The
  app-level quit hook is the single owner of final cleanup: queue and
  synchronously flush the current UI state, spawn and await shared runtime
  shutdown, then allow process exit.
- `DesktopRuntime` owns the process/home lock. A second shell must fail while
  the workbench is live, and the same external lock probe must succeed only
  after awaited shutdown and process exit. Cleanup that is merely spawned and
  abandoned is invalid.
- Opening Vibex again is a request to see the window that is already open, not
  to start a second shell. `apps/desktop/src/main.rs` claims the channel's shell
  before GPUI connects to the display server (`single_instance::claim_launch`):
  the first launch holds `<home>/.vibex-desktop-shell.lock`, publishes
  `<home>/.vibex-desktop-shell.json` (loopback port plus a per-launch token,
  owner-only), and answers activation requests on a plain thread; a later launch
  reads that record, asks the live shell to `SystemTray::restore` its window,
  and exits without opening one. The shell lock is advisory and process-scoped,
  so a crash releases it and the next launch becomes the primary; a record whose
  listener does not answer falls back to the normal launch rather than leaving
  the reader with no window at all. This claim is separate from the runtime home
  lock and never replaces it: a home owned by something else (the TUI in
  authority mode, `vibex-server`) still surfaces `desktop_runtime_home_locked`.
  `VIBEX_DESKTOP_SINGLE_INSTANCE=0` is the development escape hatch for two
  intentional shells on one home.
- A macOS Dock click on the app icon is a platform reopen request, not a new
  launch: GPUI exposes it as `Application::on_reopen`, and only the application
  entry point can register it. `apps/desktop/src/main.rs` registers
  `system_tray::handle_reopen`, which restores the window through the same
  `SystemTray::restore` path as the menu bar "Open Vibex" item. Without that
  registration the click is dropped while the menu bar entry keeps working,
  which reads as a dead Dock icon. When Vibex could not install a menu bar entry
  it quits with its last window, so the handler stays a guarded no-op instead of
  restoring a window nobody can close.
- The packaged macOS bundle carries the `icon-macos-*.png` icon-grid renditions
  instead of the full-bleed Linux/Windows artwork, because macOS draws an app
  icon exactly as provided.
- The preview shell uses the isolated preview app id/home; it must not acquire a
  user's ordinary desktop state or an existing production home.
- The preview shell stays provider-free: managed ACP adapter installation must
  not block lifecycle tests (`VIBEX_FOUNDATION_SKIP_ADAPTER_INSTALL=1`); real
  adapter installation is covered by the ACP bridge smoke gates.
- The two executors are not interchangeable. `cx.background_spawn` runs on GPUI
  `Worker-N` threads that have no Tokio reactor; `gpui_tokio::Tokio::spawn` runs
  on the process runtime `gpui_tokio::init` installs. A future that touches a
  reactor-backed Tokio API — the async `reqwest::Client`, `tokio::net`,
  `tokio::time`, `tokio::spawn`, `tokio::task::spawn_blocking`, `tokio::process`
  — must be spawned with `gpui_tokio::Tokio::spawn`. Polling one from
  `cx.background_spawn` panics with
  `there is no reactor running, must be called from the context of a Tokio 1.x runtime`
  on the worker thread and takes the workbench down with it.
  `cx.background_spawn` stays for reactor-free work: CPU parsing and rendering,
  `reqwest::blocking` calls, filesystem walks, and process spawns.

### Validation & Error Matrix

| Condition | Required result |
| --- | --- |
| Window closes without both lifecycle markers | Fail the graceful-close claim. |
| A Linux window/title-bar close callback calls `cx.quit()` | Reject the lifecycle implementation even if Wayland closes successfully; the X11 path can panic on re-entry. |
| UI-state bytes do not change or an injected non-schema sentinel survives | Fail final persistence flush. |
| A second process acquires the home while GPUI runs | Fail runtime exclusivity. |
| A second launch opens a window instead of raising the running one | Fail the launch hand-off; check both the activation answer and the window count. |
| A stale `.vibex-desktop-shell.json` stops a launch from opening any window | Fail the hand-off fallback. |
| The lock remains unavailable after exit | Fail shutdown ownership/release. |
| Process exits non-zero or before runtime-ready | Fail the affected scenario. |
| A reactor-backed future is awaited from `cx.background_spawn` | Reject it: the first DNS lookup, socket, timer, or `tokio::spawn` panics on a `Worker-N` thread. Check every settings action that reaches the network, not only its happy path. |

### Good / Base / Bad Cases

- Good: a real Wayland/X11, macOS, or Windows close dispatch exits zero in
  `quit` mode (or hides to tray/Dock and restores cleanly in
  `run_in_background` mode), rewrites UI state, awaits runtime shutdown, and
  releases the home lock before exit.
- Base: macOS Dock reopen and Windows/Linux tray restore share
  `SystemTray::restore`, and platform-specific checks verify each OS target
  before release claims.
- Bad: kill the process to exit, call `cx.quit()` inside a Linux close callback,
  or infer cleanup from `Drop` alone.

### Tests Required

- `cargo test -p vibex-desktop-runtime --locked` asserts same-home contention,
  separate preview homes, process-level contention, and crash/drop release.
- `cargo test -p vibex-desktop --locked` covers the shell contract, responsive
  viewports, settings, primitives, fonts, locales, and source-compatible
  platform branches.
- `cargo test -p vibex-desktop --lib single_instance` covers the launch claim
  against a temporary home: one owner at a time, separate channels, the
  activation round trip and its token check, a stale record, the owner-only
  record mode, and the entry point ordering that claims before it opens a
  window.
- A source-inspection test in `apps/desktop` pins every network probe to
  `gpui_tokio::Tokio::spawn`, so the executor boundary is asserted without
  opening a socket.

### Wrong vs Correct

#### Wrong (close callback calling `cx.quit()` and abandoning shutdown)

```rust
window.on_close(|_, cx| {
    tokio::spawn(runtime.shutdown());
    cx.quit();
});
```

The process may exit before state flush, runtime shutdown, and lock release
finish; on Linux X11 the nested quit can also re-enter window removal and panic.

#### Correct (app-level quit hook owns flush and shutdown)

```rust
// No Linux window-close callback calls cx.quit(); LastWindowClosed starts quit.
cx.on_app_quit(|app, cx| {
    if let Some(writer) = app.ui_writer.as_mut() {
        let _ = writer.flush();
    }
    let shutdown = app.runtime.clone().map(|runtime| {
        gpui_tokio::Tokio::spawn(cx, async move { runtime.shutdown().await })
    });
    async move {
        if let Some(shutdown) = shutdown {
            let _ = shutdown.await;
        }
    }
});
```

One app-level owner completes persistence and runtime cleanup before exit.

#### Wrong (network probe on the GPUI background executor)

```rust
// `test_connection` awaits the async `reqwest::Client`. A GPUI `Worker-N`
// thread has no Tokio reactor, so this panics the worker and the app.
let probe = cx.background_spawn(async move {
    vibex_desktop_runtime::network_proxy::test_connection(&draft).await
});
```

#### Correct (network probe on the Tokio runtime)

```rust
let probe = gpui_tokio::Tokio::spawn(cx, async move {
    vibex_desktop_runtime::network_proxy::test_connection(&draft).await
});
```

The probe still leaves the running configuration untouched; only the executor
changes. Reactor-free work stays on `cx.background_spawn`.
