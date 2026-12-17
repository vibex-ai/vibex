//! Windows-only VSync frame scheduler workaround for `gpui-fast-windows 0.1.23`.
//!
//! `gpui-fast-windows 0.1.23` creates each `HWND` hidden and shows it in an async
//! `show_initially()` task after `open_window()` calls `FrameRequest::start()`.
//! When its VSync worker wakes before `ShowWindow` completes (or whenever a
//! frame request arrives while a window is hidden, minimized, or DWM-cloaked),
//! `WindowsPlatform::begin_vsync_thread` skips `take_request()` on `!presentable`
//! windows without clearing `FrameRequest::pending`. Subsequent `request()` calls
//! observe `pending == true` and never wake the worker again, freezing all future
//! rendering until an OS-generated `WM_PAINT` (such as minimize + restore).
//!
//! Upstream fixed this in `longbridge/gpui-fast#268` (`PENDING | DEFERRED` state
//! machine), which is not yet published in `gpui-fast 0.1.23`. Until Vibex upgrades
//! to `gpui-fast >= 0.1.24`, this module wraps the stock Windows `Platform` and
//! `PlatformWindow` with the same `PENDING | DEFERRED` frame scheduler and drives
//! `RedrawWindow(..., RDW_INVALIDATE)` directly on presentable windows.

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

#[cfg(target_os = "windows")]
use std::any::Any;
#[cfg(target_os = "windows")]
use std::ffi::{OsString, c_void};
#[cfg(target_os = "windows")]
use std::path::{Path, PathBuf};
#[cfg(target_os = "windows")]
use std::ptr::NonNull;
#[cfg(target_os = "windows")]
use std::rc::Rc;
#[cfg(target_os = "windows")]
use std::sync::{LazyLock, RwLock};
#[cfg(target_os = "windows")]
use std::thread;

#[cfg(target_os = "windows")]
use anyhow::Result;
#[cfg(target_os = "windows")]
use futures_channel::oneshot;
#[cfg(target_os = "windows")]
use gpui::{
    A11yCallbacks, Action, ActivationPolicy, ActivityGuard, AnyWindowHandle, AppLifecyclePhase,
    Bounds, Capslock, ClipboardItem, ClipboardReadError, ComposedScene, Corners, CursorStyle,
    Decorations, DispatchEventResult, ExternalDragPayload, ForegroundExecutor, GpuSpecs,
    GraphicalEnvironment, KeyDownEvent, KeybindingKeystroke, Keymap, Menu, MenuItem, NativeViewId,
    OwnedMenu, PathPromptOptions, Pixels, Platform, PlatformAtlas, PlatformCompositionSurface,
    PlatformDisplay, PlatformGestures, PlatformInfo, PlatformInput, PlatformInputHandler,
    PlatformKeyboardLayout, PlatformKeyboardMapper, PlatformPopupHost, PlatformSurfaceAttachment,
    PlatformTextSystem, PlatformWindow, Point, PowerMode, PromptButton, PromptLevel,
    RequestFrameOptions, ResizeEdge, Scene, Size, SystemNotification, SystemNotificationResponse,
    SystemWindowTab, Task, TextInputConfiguration, TextInputStateChange, ThermalState,
    WindowAppearance, WindowBackgroundAppearance, WindowBounds, WindowButtonLayout,
    WindowControlArea, WindowControls, WindowDecorations, WindowInsets, WindowParams,
    WindowVisibility, WindowingRequest, accesskit, layer_shell,
};
#[cfg(target_os = "windows")]
use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, WindowHandle,
};
#[cfg(target_os = "windows")]
use smallvec::SmallVec;
#[cfg(target_os = "windows")]
use windows::Win32::{
    Foundation::HWND,
    Graphics::{
        Dwm::{
            DWM_TIMING_INFO, DWMWA_CLOAKED, DwmFlush, DwmGetCompositionTimingInfo,
            DwmGetWindowAttribute,
        },
        Gdi::{RDW_INVALIDATE, RedrawWindow},
    },
    System::Performance::QueryPerformanceFrequency,
    UI::WindowsAndMessaging::{IsIconic, IsWindow, IsWindowVisible},
};

/// A frame has been requested and the VSync worker has been woken to service it.
const PENDING: u8 = 1 << 0;
/// A frame was requested while the window was not presentable and will be
/// delivered once the window becomes presentable again.
const DEFERRED: u8 = 1 << 1;

/// Bounded poll interval for live, visible, DWM-cloaked windows holding a
/// deferred frame (Windows sends no message when DWM uncloaks a window).
const DEFERRED_POLL_INTERVAL: Duration = Duration::from_millis(250);

/// A gap longer than this between frames means the worker woke from idle and
/// should invalidate immediately without paying a `DwmFlush` stall.
const IDLE_GAP: Duration = Duration::from_millis(40);

/// Minimum plausible compositor wait duration; shorter waits mean DWM returned
/// early (e.g. occluded desktop, RDP, or monitor sleep) and we fall back to
/// sleeping one refresh interval so continuous animations cannot busy-spin.
const VSYNC_INTERVAL_THRESHOLD: Duration = Duration::from_millis(1);
const DEFAULT_VSYNC_INTERVAL: Duration = Duration::from_micros(16_666);

#[derive(Default)]
struct FrameWake {
    pending: Mutex<bool>,
    changed: Condvar,
}

impl FrameWake {
    fn request(&self) {
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        *pending = true;
        self.changed.notify_all();
    }

    fn wait(&self, stopped: &AtomicBool, poll_deferred: bool) -> bool {
        self.wait_with_timeout(stopped, poll_deferred.then_some(DEFERRED_POLL_INTERVAL))
    }

    fn wait_with_timeout(&self, stopped: &AtomicBool, poll_timeout: Option<Duration>) -> bool {
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        while !*pending && !stopped.load(Ordering::Acquire) {
            if let Some(timeout) = poll_timeout {
                let (guard, result) = self
                    .changed
                    .wait_timeout(pending, timeout)
                    .unwrap_or_else(|e| e.into_inner());
                pending = guard;
                if result.timed_out() {
                    break;
                }
            } else {
                pending = self
                    .changed
                    .wait(pending)
                    .unwrap_or_else(|e| e.into_inner());
            }
        }
        if stopped.load(Ordering::Acquire) {
            return false;
        }
        *pending = false;
        true
    }
}

struct FrameRequest {
    state: AtomicU8,
    wake: Arc<FrameWake>,
}

impl FrameRequest {
    fn new(wake: Arc<FrameWake>) -> Self {
        Self {
            state: AtomicU8::new(0),
            wake,
        }
    }

    fn request(&self) {
        if self.state.fetch_or(PENDING, Ordering::AcqRel) & PENDING == 0 {
            self.wake.request();
        }
    }

    /// Starts scheduling after the window is registered in the worker's list.
    fn start(&self) {
        self.state.fetch_or(PENDING, Ordering::Release);
        self.wake.request();
    }

    /// Atomically moves [`PENDING`] to [`DEFERRED`] for a non-presentable window
    /// so future `request()` calls can still wake the worker instead of seeing a
    /// stale pending bit forever, while remembering that a frame was requested.
    fn discard(&self) -> bool {
        let mut state = self.state.load(Ordering::Acquire);
        loop {
            if state & PENDING == 0 {
                return false;
            }
            let next = (state & !PENDING) | DEFERRED;
            match self
                .state
                .compare_exchange_weak(state, next, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => return true,
                Err(actual) => state = actual,
            }
        }
    }

    fn has_deferred(&self) -> bool {
        self.state.load(Ordering::Acquire) & DEFERRED != 0
    }

    /// Re-arms the worker when a window with a deferred frame becomes
    /// presentable again or receives input.
    fn resume_deferred(&self) {
        let mut state = self.state.load(Ordering::Acquire);
        loop {
            if state & DEFERRED == 0 {
                return;
            }
            let next = (state & !DEFERRED) | PENDING;
            match self
                .state
                .compare_exchange_weak(state, next, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(prev) => {
                    if prev & PENDING == 0 {
                        self.wake.request();
                    }
                    return;
                }
                Err(actual) => state = actual,
            }
        }
    }

    fn take(&self) -> bool {
        self.state.swap(0, Ordering::AcqRel) != 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WindowPresentation {
    Destroyed,
    Presentable,
    HiddenOrMinimized,
    CloakedVisible,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SweepOutcome {
    Idle,
    Redraw,
    PollDeferred,
    Remove,
}

/// Evaluates one tracked window during a VSync worker sweep.
///
/// Mirrors `longbridge/gpui-fast#268`: when a window is not presentable, any
/// `PENDING` bit is atomically moved to `DEFERRED` and presentability is
/// re-checked so a concurrent `ShowWindow` + `request()` cannot lose a wakeup.
/// Only live, visible, DWM-cloaked windows request bounded polling; hidden and
/// minimized windows stay asleep until a visibility/resize/input callback runs.
fn sweep_window(request: &FrameRequest, probe: impl Fn() -> WindowPresentation) -> SweepOutcome {
    match probe() {
        WindowPresentation::Destroyed => SweepOutcome::Remove,
        WindowPresentation::Presentable => {
            if request.take() {
                SweepOutcome::Redraw
            } else {
                SweepOutcome::Idle
            }
        }
        WindowPresentation::HiddenOrMinimized | WindowPresentation::CloakedVisible => {
            let _discarded = request.discard();
            if !request.has_deferred() {
                return SweepOutcome::Idle;
            }
            match probe() {
                WindowPresentation::Destroyed => SweepOutcome::Remove,
                WindowPresentation::Presentable => {
                    request.resume_deferred();
                    SweepOutcome::Idle
                }
                WindowPresentation::CloakedVisible => SweepOutcome::PollDeferred,
                WindowPresentation::HiddenOrMinimized => SweepOutcome::Idle,
            }
        }
    }
}

/// Converts a tick ratio `counts / ticks_per_second` into a [`Duration`].
fn duration_from_ratio(counts: u64, ticks_per_second: u64) -> Option<Duration> {
    if counts == 0 || ticks_per_second == 0 {
        return None;
    }
    let micros = (u128::from(counts).saturating_mul(1_000_000)) / u128::from(ticks_per_second);
    u64::try_from(micros).ok().map(Duration::from_micros)
}

/// Paces the VSync worker: wakes from idle draw immediately, while continuous
/// frames wait on DWM VSync with a fallback sleep if DWM returns early or fails.
struct VSyncPacer<F> {
    interval: Duration,
    last_frame: Option<Instant>,
    wait_fn: F,
}

impl<F: FnMut() -> bool> VSyncPacer<F> {
    fn new(interval: Duration, wait_fn: F) -> Self {
        Self {
            interval,
            last_frame: None,
            wait_fn,
        }
    }

    fn pace(&mut self) -> bool {
        let idle = self.last_frame.is_none_or(|at| at.elapsed() > IDLE_GAP);
        let used_vsync = if idle {
            false
        } else {
            let start = Instant::now();
            let ok = (self.wait_fn)();
            if !ok || start.elapsed() < VSYNC_INTERVAL_THRESHOLD {
                std::thread::sleep(self.interval);
                false
            } else {
                true
            }
        };
        self.last_frame = Some(Instant::now());
        used_vsync
    }
}

#[cfg(target_os = "windows")]
static QPC_TICKS_PER_SECOND: LazyLock<u64> = LazyLock::new(|| {
    let mut frequency = 0i64;
    // SAFETY: `QueryPerformanceFrequency` writes a valid `i64` to the provided pointer.
    if unsafe { QueryPerformanceFrequency(&mut frequency) }.is_ok() && frequency > 0 {
        frequency as u64
    } else {
        0
    }
});

#[cfg(target_os = "windows")]
fn dwm_vsync_interval() -> Duration {
    let mut timing_info = DWM_TIMING_INFO {
        cbSize: std::mem::size_of::<DWM_TIMING_INFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `timing_info` has its `cbSize` initialized as required by Win32.
    if unsafe { DwmGetCompositionTimingInfo(HWND::default(), &mut timing_info) }.is_err() {
        return DEFAULT_VSYNC_INTERVAL;
    }
    if let Some(interval) = duration_from_ratio(timing_info.qpcRefreshPeriod, *QPC_TICKS_PER_SECOND)
        && interval >= VSYNC_INTERVAL_THRESHOLD
    {
        return interval;
    }
    duration_from_ratio(
        u64::from(timing_info.rateRefresh.uiDenominator),
        u64::from(timing_info.rateRefresh.uiNumerator),
    )
    .filter(|interval| *interval >= VSYNC_INTERVAL_THRESHOLD)
    .unwrap_or(DEFAULT_VSYNC_INTERVAL)
}

#[cfg(target_os = "windows")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct RawHwnd(isize);

#[cfg(target_os = "windows")]
impl RawHwnd {
    fn from_hwnd(hwnd: HWND) -> Self {
        Self(hwnd.0 as isize)
    }

    fn as_hwnd(self) -> HWND {
        HWND(self.0 as *mut c_void)
    }
}

#[cfg(target_os = "windows")]
fn is_window_cloaked(hwnd: HWND) -> bool {
    let mut cloaked = 0u32;
    // SAFETY: `cloaked` is a valid `u32` output buffer matching `cbAttribute`.
    unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&raw mut cloaked).cast(),
            std::mem::size_of::<u32>() as u32,
        )
    }
    .is_ok_and(|()| cloaked != 0)
}

#[cfg(target_os = "windows")]
fn probe_window_presentation(hwnd: HWND) -> WindowPresentation {
    // SAFETY: Win32 `IsWindow`, `IsWindowVisible`, and `IsIconic` safely inspect any HWND.
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool() {
            return WindowPresentation::Destroyed;
        }
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return WindowPresentation::HiddenOrMinimized;
        }
    }
    if is_window_cloaked(hwnd) {
        WindowPresentation::CloakedVisible
    } else {
        WindowPresentation::Presentable
    }
}

#[cfg(target_os = "windows")]
struct TrackedWindow {
    hwnd: RawHwnd,
    request: Arc<FrameRequest>,
}

#[cfg(target_os = "windows")]
struct WindowsFrameScheduler {
    wake: Arc<FrameWake>,
    windows: RwLock<Vec<TrackedWindow>>,
    stop: Arc<AtomicBool>,
    worker_started: Mutex<bool>,
}

#[cfg(target_os = "windows")]
impl WindowsFrameScheduler {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            wake: Arc::new(FrameWake::default()),
            windows: RwLock::new(Vec::new()),
            stop: Arc::new(AtomicBool::new(false)),
            worker_started: Mutex::new(false),
        })
    }

    fn register(self: &Arc<Self>, hwnd: RawHwnd) -> Arc<FrameRequest> {
        let request = Arc::new(FrameRequest::new(Arc::clone(&self.wake)));
        {
            let mut windows = self.windows.write().unwrap_or_else(|e| e.into_inner());
            windows.retain(|existing| existing.hwnd != hwnd);
            windows.push(TrackedWindow {
                hwnd,
                request: Arc::clone(&request),
            });
        }
        self.ensure_worker_started();
        request.start();
        request
    }

    fn unregister(&self, hwnd: RawHwnd) {
        let mut windows = self.windows.write().unwrap_or_else(|e| e.into_inner());
        windows.retain(|existing| existing.hwnd != hwnd);
    }

    fn stop(&self) {
        self.stop.store(true, Ordering::Release);
        self.wake.request();
    }

    fn ensure_worker_started(self: &Arc<Self>) {
        let mut started = self
            .worker_started
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if *started || self.stop.load(Ordering::Acquire) {
            return;
        }
        let weak = Arc::downgrade(self);
        let wake = Arc::clone(&self.wake);
        let stop = Arc::clone(&self.stop);
        match thread::Builder::new()
            .name("VibexWindowsFrameSchedule".to_string())
            .spawn(move || {
                let mut pacer = VSyncPacer::new(dwm_vsync_interval(), || {
                    // SAFETY: `DwmFlush` has no pointer preconditions and is thread-safe.
                    unsafe { DwmFlush().is_ok() }
                });
                let mut poll_deferred = false;
                while wake.wait(&stop, poll_deferred) {
                    poll_deferred = false;
                    let _ = pacer.pace();
                    if stop.load(Ordering::Acquire) {
                        break;
                    }
                    let Some(scheduler) = weak.upgrade() else {
                        break;
                    };
                    let snapshot: Vec<(RawHwnd, Arc<FrameRequest>)> = {
                        let windows = scheduler.windows.read().unwrap_or_else(|e| e.into_inner());
                        windows
                            .iter()
                            .map(|entry| (entry.hwnd, Arc::clone(&entry.request)))
                            .collect()
                    };
                    let mut dead_hwnds = Vec::new();
                    for (raw_hwnd, request) in snapshot {
                        let hwnd = raw_hwnd.as_hwnd();
                        match sweep_window(&request, || probe_window_presentation(hwnd)) {
                            SweepOutcome::Idle => {}
                            SweepOutcome::Redraw => {
                                // SAFETY: `RDW_INVALIDATE` asynchronously marks the window
                                // dirty without re-entering its window procedure synchronously.
                                unsafe {
                                    let _ = RedrawWindow(Some(hwnd), None, None, RDW_INVALIDATE);
                                }
                            }
                            SweepOutcome::PollDeferred => {
                                poll_deferred = true;
                            }
                            SweepOutcome::Remove => {
                                dead_hwnds.push(raw_hwnd);
                            }
                        }
                    }
                    if !dead_hwnds.is_empty() {
                        let mut windows =
                            scheduler.windows.write().unwrap_or_else(|e| e.into_inner());
                        windows.retain(|entry| !dead_hwnds.contains(&entry.hwnd));
                    }
                }
            }) {
            Ok(_) => {
                *started = true;
            }
            Err(error) => {
                tracing::error!("failed to spawn Windows frame scheduler thread: {error}");
            }
        }
    }
}

#[cfg(target_os = "windows")]
impl Drop for WindowsFrameScheduler {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Builds the Windows GPUI [`Platform`] wrapped with the fixed `PENDING | DEFERRED`
/// frame scheduler.
#[cfg(target_os = "windows")]
pub fn platform() -> Rc<dyn Platform> {
    let inner = gpui_platform::current_platform(false);
    Rc::new(WindowsFrameSchedulePlatform {
        inner,
        scheduler: WindowsFrameScheduler::new(),
    })
}

/// Wraps a Windows [`PlatformWindow`] so GPUI's `frame_waker` and `schedule_frame`
/// route through [`WindowsFrameScheduler`] instead of `gpui-fast-windows 0.1.23`'s
/// lossy single-bit `FrameRequest`.
#[cfg(target_os = "windows")]
struct WindowsFrameScheduleWindow {
    inner: Box<dyn PlatformWindow>,
    hwnd: RawHwnd,
    request: Arc<FrameRequest>,
    scheduler: Arc<WindowsFrameScheduler>,
}

#[cfg(target_os = "windows")]
impl Drop for WindowsFrameScheduleWindow {
    fn drop(&mut self) {
        self.scheduler.unregister(self.hwnd);
    }
}

#[cfg(target_os = "windows")]
impl HasWindowHandle for WindowsFrameScheduleWindow {
    fn window_handle(&self) -> std::result::Result<WindowHandle<'_>, HandleError> {
        self.inner.window_handle()
    }
}

#[cfg(target_os = "windows")]
impl HasDisplayHandle for WindowsFrameScheduleWindow {
    fn display_handle(&self) -> std::result::Result<DisplayHandle<'_>, HandleError> {
        self.inner.display_handle()
    }
}

#[cfg(target_os = "windows")]
impl PlatformWindow for WindowsFrameScheduleWindow {
    fn bounds(&self) -> Bounds<Pixels> {
        self.inner.bounds()
    }

    fn is_maximized(&self) -> bool {
        self.inner.is_maximized()
    }

    fn window_bounds(&self) -> WindowBounds {
        self.inner.window_bounds()
    }

    fn content_size(&self) -> Size<Pixels> {
        self.inner.content_size()
    }

    fn visual_viewport_bounds(&self) -> Bounds<Pixels> {
        self.inner.visual_viewport_bounds()
    }

    fn on_visual_viewport_changed(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_visual_viewport_changed(callback);
    }

    fn prepare_frame(&self) -> bool {
        self.inner.prepare_frame()
    }

    fn resize(&mut self, size: Size<Pixels>) {
        self.inner.resize(size);
    }

    fn scale_factor(&self) -> f32 {
        self.inner.scale_factor()
    }

    fn appearance(&self) -> WindowAppearance {
        self.inner.appearance()
    }

    fn display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        self.inner.display()
    }

    fn mouse_position(&self) -> Point<Pixels> {
        self.inner.mouse_position()
    }

    fn modifiers(&self) -> gpui::Modifiers {
        self.inner.modifiers()
    }

    fn capslock(&self) -> Capslock {
        self.inner.capslock()
    }

    fn set_input_handler(&mut self, input_handler: PlatformInputHandler) {
        self.inner.set_input_handler(input_handler);
    }

    fn take_input_handler(&mut self) -> Option<PlatformInputHandler> {
        self.inner.take_input_handler()
    }

    fn set_text_input_configuration(&mut self, configuration: TextInputConfiguration) {
        self.inner.set_text_input_configuration(configuration);
    }

    fn prompt(
        &self,
        level: PromptLevel,
        msg: &str,
        detail: Option<&str>,
        answers: &[PromptButton],
    ) -> Option<oneshot::Receiver<usize>> {
        self.inner.prompt(level, msg, detail, answers)
    }

    fn activate(&self) {
        self.inner.activate();
        self.request.resume_deferred();
    }

    fn request_attention(&self) {
        self.inner.request_attention();
    }

    fn is_active(&self) -> bool {
        self.inner.is_active()
    }

    fn visibility(&self) -> WindowVisibility {
        self.inner.visibility()
    }

    fn is_hovered(&self) -> bool {
        self.inner.is_hovered()
    }

    fn background_appearance(&self) -> WindowBackgroundAppearance {
        self.inner.background_appearance()
    }

    fn set_title(&mut self, title: &str) {
        self.inner.set_title(title);
    }

    fn set_background_appearance(&self, background_appearance: WindowBackgroundAppearance) {
        self.inner.set_background_appearance(background_appearance);
    }

    fn minimize(&self) {
        self.inner.minimize();
    }

    fn zoom(&self) {
        self.inner.zoom();
        self.request.resume_deferred();
    }

    fn toggle_fullscreen(&self) {
        self.inner.toggle_fullscreen();
        self.request.resume_deferred();
    }

    fn is_fullscreen(&self) -> bool {
        self.inner.is_fullscreen()
    }

    fn debug_state(&self) -> serde_json::Value {
        self.inner.debug_state()
    }

    fn frame_waker(&self) -> Option<Rc<dyn Fn()>> {
        let request = Arc::clone(&self.request);
        Some(Rc::new(move || request.request()))
    }

    fn on_request_frame(&self, callback: Box<dyn FnMut(RequestFrameOptions)>) {
        self.inner.on_request_frame(callback);
    }

    fn on_input(&self, mut callback: Box<dyn FnMut(PlatformInput) -> DispatchEventResult>) {
        let request = Arc::clone(&self.request);
        self.inner.on_input(Box::new(move |event| {
            let result = callback(event);
            request.resume_deferred();
            result
        }));
    }

    fn on_active_status_change(&self, mut callback: Box<dyn FnMut(bool)>) {
        let request = Arc::clone(&self.request);
        self.inner.on_active_status_change(Box::new(move |active| {
            callback(active);
            if active {
                request.resume_deferred();
            }
        }));
    }

    fn on_visibility_change(&self, mut callback: Box<dyn FnMut(WindowVisibility)>) {
        let request = Arc::clone(&self.request);
        self.inner.on_visibility_change(Box::new(move |visibility| {
            callback(visibility);
            if visibility == WindowVisibility::Visible {
                request.resume_deferred();
            }
        }));
    }

    fn on_hover_status_change(&self, callback: Box<dyn FnMut(bool)>) {
        self.inner.on_hover_status_change(callback);
    }

    fn on_resize(&self, mut callback: Box<dyn FnMut(Size<Pixels>, f32)>) {
        let request = Arc::clone(&self.request);
        self.inner.on_resize(Box::new(move |size, scale_factor| {
            callback(size, scale_factor);
            request.resume_deferred();
        }));
    }

    fn on_moved(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_moved(callback);
    }

    fn on_display_changed(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_display_changed(callback);
    }

    fn on_should_close(&self, callback: Box<dyn FnMut() -> bool>) {
        self.inner.on_should_close(callback);
    }

    fn on_hit_test_window_control(&self, callback: Box<dyn FnMut() -> Option<WindowControlArea>>) {
        self.inner.on_hit_test_window_control(callback);
    }

    fn on_close(&self, callback: Box<dyn FnOnce()>) {
        let scheduler = Arc::clone(&self.scheduler);
        let hwnd = self.hwnd;
        self.inner.on_close(Box::new(move || {
            scheduler.unregister(hwnd);
            callback();
        }));
    }

    unsafe fn attach_native_view(
        &self,
        id: NativeViewId,
        view: NonNull<c_void>,
    ) -> Option<Box<dyn Any>> {
        // SAFETY: Caller upholds the `PlatformWindow::attach_native_view` contract.
        unsafe { self.inner.attach_native_view(id, view) }
    }

    fn set_focused_native_view(&self, id: Option<NativeViewId>) {
        self.inner.set_focused_native_view(id);
    }

    fn on_hit_test_native_view(
        &self,
        callback: Box<dyn FnMut(Point<Pixels>) -> Option<NativeViewId>>,
    ) {
        self.inner.on_hit_test_native_view(callback);
    }

    fn on_native_view_focused(&self, callback: Box<dyn FnMut(NativeViewId)>) {
        self.inner.on_native_view_focused(callback);
    }

    fn on_key_down_before_native_view(&self, callback: Box<dyn FnMut(KeyDownEvent) -> bool>) {
        self.inner.on_key_down_before_native_view(callback);
    }

    fn on_appearance_changed(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_appearance_changed(callback);
    }

    fn on_button_layout_changed(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_button_layout_changed(callback);
    }

    fn draw(&self, scene: &Scene) {
        self.inner.draw(scene);
    }

    fn draw_composed(&self, scene: ComposedScene<'_>) {
        self.inner.draw_composed(scene);
    }

    fn enable_window_composition(&self) -> Result<()> {
        self.inner.enable_window_composition()
    }

    fn create_native_surface(&self) -> Result<Rc<dyn PlatformSurfaceAttachment>> {
        self.inner.create_native_surface()
    }

    fn set_composition_order(&self, fast_surfaces: &[PlatformCompositionSurface]) -> Result<()> {
        self.inner.set_composition_order(fast_surfaces)
    }

    fn popup_host(&self) -> Option<&dyn PlatformPopupHost> {
        self.inner.popup_host()
    }

    fn schedule_frame(&self) {
        self.request.request();
    }

    fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        self.inner.sprite_atlas()
    }

    fn is_subpixel_rendering_supported(&self) -> bool {
        self.inner.is_subpixel_rendering_supported()
    }

    fn get_title(&self) -> String {
        self.inner.get_title()
    }

    fn tabbed_windows(&self) -> Option<Vec<SystemWindowTab>> {
        self.inner.tabbed_windows()
    }

    fn tab_bar_visible(&self) -> bool {
        self.inner.tab_bar_visible()
    }

    fn set_edited(&mut self, edited: bool) {
        self.inner.set_edited(edited);
    }

    fn set_document_path(&self, path: Option<&Path>) {
        self.inner.set_document_path(path);
    }

    fn can_preview_files(&self) -> bool {
        self.inner.can_preview_files()
    }

    fn preview_file(&self, path: &Path, dismiss_keystrokes: Vec<KeybindingKeystroke>) {
        self.inner.preview_file(path, dismiss_keystrokes);
    }

    fn toggle_simple_fullscreen(&self) {
        self.inner.toggle_simple_fullscreen();
    }

    fn is_simple_fullscreen(&self) -> bool {
        self.inner.is_simple_fullscreen()
    }

    fn show_character_palette(&self) {
        self.inner.show_character_palette();
    }

    fn titlebar_double_click(&self, is_resizable: bool, is_minimizable: bool) {
        self.inner
            .titlebar_double_click(is_resizable, is_minimizable);
    }

    fn on_move_tab_to_new_window(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_move_tab_to_new_window(callback);
    }

    fn on_merge_all_windows(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_merge_all_windows(callback);
    }

    fn on_select_previous_tab(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_select_previous_tab(callback);
    }

    fn on_select_next_tab(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_select_next_tab(callback);
    }

    fn on_toggle_tab_bar(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_toggle_tab_bar(callback);
    }

    fn merge_all_windows(&self) {
        self.inner.merge_all_windows();
    }

    fn move_tab_to_new_window(&self) {
        self.inner.move_tab_to_new_window();
    }

    fn toggle_window_tab_overview(&self) {
        self.inner.toggle_window_tab_overview();
    }

    fn set_tabbing_identifier(&self, identifier: Option<String>) {
        self.inner.set_tabbing_identifier(identifier);
    }

    fn native_window_state(&self) -> Option<Vec<u8>> {
        self.inner.native_window_state()
    }

    fn restore_native_window_state(&self, state: &[u8]) {
        self.inner.restore_native_window_state(state);
    }

    fn get_raw_handle(&self) -> HWND {
        self.inner.get_raw_handle()
    }

    fn inner_window_bounds(&self) -> WindowBounds {
        self.inner.inner_window_bounds()
    }

    fn request_decorations(&self, decorations: WindowDecorations) {
        self.inner.request_decorations(decorations);
    }

    fn show_window_menu(&self, position: Point<Pixels>) {
        self.inner.show_window_menu(position);
    }

    fn start_window_move(&self) {
        self.inner.start_window_move();
    }

    fn can_start_external_drag(&self) -> bool {
        self.inner.can_start_external_drag()
    }

    fn start_external_drag(&self, payload: &ExternalDragPayload) -> bool {
        self.inner.start_external_drag(payload)
    }

    fn start_window_resize(&self, edge: ResizeEdge) {
        self.inner.start_window_resize(edge);
    }

    fn set_exclusive_zone(&self, zone: Pixels) {
        self.inner.set_exclusive_zone(zone);
    }

    fn set_exclusive_edge(&self, edge: layer_shell::Anchor) {
        self.inner.set_exclusive_edge(edge);
    }

    fn set_input_region(&self, region: Option<&[Bounds<Pixels>]>) {
        self.inner.set_input_region(region);
    }

    fn window_decorations(&self) -> Decorations {
        self.inner.window_decorations()
    }

    fn set_app_id(&mut self, app_id: &str) {
        self.inner.set_app_id(app_id);
    }

    fn map_window(&mut self) -> Result<()> {
        self.inner.map_window()
    }

    fn window_controls(&self) -> WindowControls {
        self.inner.window_controls()
    }

    fn set_client_inset(&self, inset: Pixels) {
        self.inner.set_client_inset(inset);
    }

    fn set_client_corner_radii(&self, radii: Corners<Pixels>) {
        self.inner.set_client_corner_radii(radii);
    }

    fn gpu_specs(&self) -> Option<GpuSpecs> {
        self.inner.gpu_specs()
    }

    fn update_ime_position(&self, bounds: Bounds<Pixels>) {
        self.inner.update_ime_position(bounds);
    }

    fn insets(&self) -> WindowInsets {
        self.inner.insets()
    }

    fn on_insets_changed(&self, callback: Box<dyn FnMut(WindowInsets)>) {
        self.inner.on_insets_changed(callback);
    }

    fn set_back_handler(&self, callback: Box<dyn FnMut()>) {
        self.inner.set_back_handler(callback);
    }

    fn set_back_enabled(&self, enabled: bool) {
        self.inner.set_back_enabled(enabled);
    }

    fn show_soft_keyboard(&self) {
        self.inner.show_soft_keyboard();
    }

    fn hide_soft_keyboard(&self) {
        self.inner.hide_soft_keyboard();
    }

    fn text_input_state_changed(&self, change: TextInputStateChange) {
        self.inner.text_input_state_changed(change);
    }

    fn play_system_bell(&self) {
        self.inner.play_system_bell();
    }

    fn a11y_init(&self, callbacks: A11yCallbacks) {
        self.inner.a11y_init(callbacks);
    }

    fn a11y_tree_update(&self, tree_update: accesskit::TreeUpdate) {
        self.inner.a11y_tree_update(tree_update);
    }

    fn a11y_update_window_bounds(&self) {
        self.inner.a11y_update_window_bounds();
    }
}

/// Delegates every [`Platform`] call to the real Windows platform while wrapping
/// opened windows with [`WindowsFrameScheduleWindow`].
#[cfg(target_os = "windows")]
struct WindowsFrameSchedulePlatform {
    inner: Rc<dyn Platform>,
    scheduler: Arc<WindowsFrameScheduler>,
}

#[cfg(target_os = "windows")]
impl Platform for WindowsFrameSchedulePlatform {
    fn platform_info(&self) -> PlatformInfo {
        self.inner.platform_info()
    }

    fn foreground_executor(&self) -> ForegroundExecutor {
        self.inner.foreground_executor()
    }

    fn text_system(&self) -> Arc<dyn PlatformTextSystem> {
        self.inner.text_system()
    }

    fn run(&self, on_finish_launching: Box<dyn 'static + FnOnce()>) {
        self.inner.run(on_finish_launching);
        self.scheduler.stop();
    }

    fn quit(&self) {
        self.inner.quit()
    }

    fn set_initial_windowing(&self, request: WindowingRequest) {
        self.inner.set_initial_windowing(request)
    }

    fn request_windowing(&self, request: WindowingRequest) -> Task<Result<()>> {
        self.inner.request_windowing(request)
    }

    fn restart(&self, binary_path: Option<PathBuf>, arguments: Vec<OsString>) {
        self.inner.restart(binary_path, arguments)
    }

    fn activate(&self, ignoring_other_apps: bool) {
        self.inner.activate(ignoring_other_apps)
    }

    fn set_activation_policy(&self, policy: ActivationPolicy) {
        self.inner.set_activation_policy(policy)
    }

    fn hide(&self) {
        self.inner.hide()
    }

    fn hide_other_apps(&self) {
        self.inner.hide_other_apps()
    }

    fn unhide_other_apps(&self) {
        self.inner.unhide_other_apps()
    }

    fn displays(&self) -> Vec<Rc<dyn PlatformDisplay>> {
        self.inner.displays()
    }

    fn primary_display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        self.inner.primary_display()
    }

    fn on_displays_changed(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_displays_changed(callback)
    }

    fn active_window(&self) -> Option<AnyWindowHandle> {
        self.inner.active_window()
    }

    fn window_stack(&self) -> Option<Vec<AnyWindowHandle>> {
        self.inner.window_stack()
    }

    fn open_window(
        &self,
        handle: AnyWindowHandle,
        options: WindowParams,
    ) -> Result<Box<dyn PlatformWindow>> {
        let window = self.inner.open_window(handle, options)?;
        let hwnd = RawHwnd::from_hwnd(window.get_raw_handle());
        let request = self.scheduler.register(hwnd);
        Ok(Box::new(WindowsFrameScheduleWindow {
            inner: window,
            hwnd,
            request,
            scheduler: Arc::clone(&self.scheduler),
        }) as Box<dyn PlatformWindow>)
    }

    fn window_appearance(&self) -> WindowAppearance {
        self.inner.window_appearance()
    }

    fn set_window_appearance(&self, appearance: Option<WindowAppearance>) {
        self.inner.set_window_appearance(appearance)
    }

    fn button_layout(&self) -> Option<WindowButtonLayout> {
        self.inner.button_layout()
    }

    fn text_scale_factor(&self) -> f32 {
        self.inner.text_scale_factor()
    }

    fn on_text_scale_factor_change(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_text_scale_factor_change(callback)
    }

    fn open_url(&self, url: &str) {
        self.inner.open_url(url)
    }

    fn on_open_urls(&self, callback: Box<dyn FnMut(Vec<String>)>) {
        self.inner.on_open_urls(callback)
    }

    fn register_url_scheme(&self, url: &str) -> Task<Result<()>> {
        self.inner.register_url_scheme(url)
    }

    fn prompt_for_paths(
        &self,
        options: PathPromptOptions,
    ) -> oneshot::Receiver<Result<Option<Vec<PathBuf>>>> {
        self.inner.prompt_for_paths(options)
    }

    fn prompt_for_new_path(
        &self,
        directory: &Path,
        suggested_name: Option<&str>,
    ) -> oneshot::Receiver<Result<Option<PathBuf>>> {
        self.inner.prompt_for_new_path(directory, suggested_name)
    }

    fn can_select_mixed_files_and_dirs(&self) -> bool {
        self.inner.can_select_mixed_files_and_dirs()
    }

    fn reveal_path(&self, path: &Path) {
        self.inner.reveal_path(path)
    }

    fn open_with_system(&self, path: &Path) {
        self.inner.open_with_system(path)
    }

    fn on_quit(&self, callback: Box<dyn FnMut() -> bool>) {
        self.inner.on_quit(callback)
    }

    fn on_reopen(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_reopen(callback)
    }

    fn on_system_sleep(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_system_sleep(callback)
    }

    fn on_system_wake(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_system_wake(callback)
    }

    fn on_app_lifecycle(&self, callback: Box<dyn FnMut(AppLifecyclePhase)>) {
        self.inner.on_app_lifecycle(callback)
    }

    fn on_memory_warning(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_memory_warning(callback)
    }

    fn gestures(&self) -> Option<Rc<dyn PlatformGestures>> {
        self.inner.gestures()
    }

    fn set_menus(&self, menus: Vec<Menu>, keymap: &Keymap) {
        self.inner.set_menus(menus, keymap)
    }

    fn get_menus(&self) -> Option<Vec<OwnedMenu>> {
        self.inner.get_menus()
    }

    fn set_dock_menu(&self, menu: Vec<MenuItem>, keymap: &Keymap) {
        self.inner.set_dock_menu(menu, keymap)
    }

    fn perform_dock_menu_action(&self, action: usize) {
        self.inner.perform_dock_menu_action(action)
    }

    fn add_recent_document(&self, path: &Path) {
        self.inner.add_recent_document(path)
    }

    fn update_jump_list(
        &self,
        menus: Vec<MenuItem>,
        entries: Vec<SmallVec<[PathBuf; 2]>>,
    ) -> Task<Vec<SmallVec<[PathBuf; 2]>>> {
        self.inner.update_jump_list(menus, entries)
    }

    fn on_app_menu_action(&self, callback: Box<dyn FnMut(&dyn Action)>) {
        self.inner.on_app_menu_action(callback)
    }

    fn on_will_open_app_menu(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_will_open_app_menu(callback)
    }

    fn on_validate_app_menu_command(&self, callback: Box<dyn FnMut(&dyn Action) -> bool>) {
        self.inner.on_validate_app_menu_command(callback)
    }

    fn debug_state(&self) -> serde_json::Value {
        self.inner.debug_state()
    }

    fn thermal_state(&self) -> ThermalState {
        self.inner.thermal_state()
    }

    fn on_thermal_state_change(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_thermal_state_change(callback)
    }

    fn prevent_idle_sleep(&self, reason: &str) -> Task<Result<ActivityGuard>> {
        self.inner.prevent_idle_sleep(reason)
    }

    fn power_mode(&self) -> PowerMode {
        self.inner.power_mode()
    }

    fn on_power_mode_change(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_power_mode_change(callback)
    }

    fn set_app_identity(&self, identifier: &str, name: &str) {
        self.inner.set_app_identity(identifier, name)
    }

    fn show_system_notification(&self, notification: SystemNotification) {
        self.inner.show_system_notification(notification)
    }

    fn dismiss_system_notification(&self, tag: &str) -> Task<()> {
        self.inner.dismiss_system_notification(tag)
    }

    fn on_system_notification_response(
        &self,
        callback: Box<dyn FnMut(SystemNotificationResponse)>,
    ) {
        self.inner.on_system_notification_response(callback)
    }

    fn compositor_name(&self) -> &'static str {
        self.inner.compositor_name()
    }

    fn graphical_environment(&self) -> Option<GraphicalEnvironment> {
        self.inner.graphical_environment()
    }

    fn app_path(&self) -> Result<PathBuf> {
        self.inner.app_path()
    }

    fn path_for_auxiliary_executable(&self, name: &str) -> Result<PathBuf> {
        self.inner.path_for_auxiliary_executable(name)
    }

    fn set_cursor_style(&self, style: CursorStyle) {
        self.inner.set_cursor_style(style)
    }

    fn hide_cursor_until_mouse_moves(&self) {
        self.inner.hide_cursor_until_mouse_moves()
    }

    fn is_cursor_visible(&self) -> bool {
        self.inner.is_cursor_visible()
    }

    fn should_auto_hide_scrollbars(&self) -> bool {
        self.inner.should_auto_hide_scrollbars()
    }

    fn read_from_clipboard(&self) -> Option<ClipboardItem> {
        self.inner.read_from_clipboard()
    }

    fn write_to_clipboard(&self, item: ClipboardItem) {
        self.inner.write_to_clipboard(item)
    }

    fn read_from_clipboard_async(&self) -> Task<Result<Option<ClipboardItem>, ClipboardReadError>> {
        self.inner.read_from_clipboard_async()
    }

    fn write_credentials(&self, url: &str, username: &str, password: &[u8]) -> Task<Result<()>> {
        self.inner.write_credentials(url, username, password)
    }

    fn read_credentials(&self, url: &str) -> Task<Result<Option<(String, Vec<u8>)>>> {
        self.inner.read_credentials(url)
    }

    fn delete_credentials(&self, url: &str) -> Task<Result<()>> {
        self.inner.delete_credentials(url)
    }

    fn keyboard_layout(&self) -> Box<dyn PlatformKeyboardLayout> {
        self.inner.keyboard_layout()
    }

    fn keyboard_mapper(&self) -> Rc<dyn PlatformKeyboardMapper> {
        self.inner.keyboard_mapper()
    }

    fn on_keyboard_layout_change(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_keyboard_layout_change(callback)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DEFAULT_VSYNC_INTERVAL, DEFERRED, FrameRequest, FrameWake, PENDING, SweepOutcome,
        VSYNC_INTERVAL_THRESHOLD, VSyncPacer, WindowPresentation, duration_from_ratio,
        sweep_window,
    };
    use std::cell::Cell;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, mpsc};
    use std::thread;
    use std::time::Duration;

    #[test]
    fn hidden_startup_sweep_does_not_lose_subsequent_wakeup() {
        let wake = Arc::new(FrameWake::default());
        let request = FrameRequest::new(Arc::clone(&wake));
        let stop = AtomicBool::new(false);

        // Mirrors `open_window()` waking the VSync worker before `show_initially()`
        // makes the HWND visible.
        request.start();
        assert!(wake.wait(&stop, false));

        // Worker sweeps while the HWND is still hidden: PENDING moves to DEFERRED
        // without arming a background poll.
        assert_eq!(
            sweep_window(&request, || WindowPresentation::HiddenOrMinimized),
            SweepOutcome::Idle
        );
        assert!(request.has_deferred());
        assert_eq!(request.state.load(Ordering::Acquire), DEFERRED);
        assert!(!*wake.pending.lock().unwrap());

        // Later user click / `cx.notify()` calls `request()`: because PENDING was
        // cleared on discard, this MUST wake the worker instead of stalling.
        request.request();
        assert_eq!(request.state.load(Ordering::Acquire), PENDING | DEFERRED);
        assert!(*wake.pending.lock().unwrap());
        assert!(wake.wait(&stop, false));

        // Now the window is presentable: sweep consumes the request and redraws.
        assert_eq!(
            sweep_window(&request, || WindowPresentation::Presentable),
            SweepOutcome::Redraw
        );
        assert_eq!(request.state.load(Ordering::Acquire), 0);
        assert_eq!(
            sweep_window(&request, || WindowPresentation::Presentable),
            SweepOutcome::Idle
        );
    }

    #[test]
    fn resume_deferred_wakes_worker_after_minimize_restore() {
        let wake = Arc::new(FrameWake::default());
        let request = FrameRequest::new(Arc::clone(&wake));
        let stop = AtomicBool::new(false);

        request.request();
        assert!(wake.wait(&stop, false));
        assert_eq!(
            sweep_window(&request, || WindowPresentation::HiddenOrMinimized),
            SweepOutcome::Idle
        );
        assert!(request.has_deferred());
        assert!(!*wake.pending.lock().unwrap());

        // Visibility / restore callback resumes the deferred frame.
        request.resume_deferred();
        assert_eq!(request.state.load(Ordering::Acquire), PENDING);
        assert!(*wake.pending.lock().unwrap());
        assert!(wake.wait(&stop, false));
        assert_eq!(
            sweep_window(&request, || WindowPresentation::Presentable),
            SweepOutcome::Redraw
        );
        assert_eq!(request.state.load(Ordering::Acquire), 0);
    }

    #[test]
    fn cloaked_window_arms_bounded_deferred_poll_until_uncloaked() {
        let wake = Arc::new(FrameWake::default());
        let request = FrameRequest::new(Arc::clone(&wake));
        let stop = AtomicBool::new(false);

        request.request();
        assert!(wake.wait(&stop, false));
        assert_eq!(
            sweep_window(&request, || WindowPresentation::CloakedVisible),
            SweepOutcome::PollDeferred
        );
        assert!(request.has_deferred());

        // A bounded timeout wait must wake without needing a Win32 message.
        assert!(wake.wait_with_timeout(&stop, Some(Duration::from_millis(5))));

        // Once uncloaked, the next sweep delivers the deferred frame and stops polling.
        assert_eq!(
            sweep_window(&request, || WindowPresentation::Presentable),
            SweepOutcome::Redraw
        );
        assert!(!request.has_deferred());
    }

    #[test]
    fn show_race_between_initial_probe_and_discard_rearms_worker() {
        let wake = Arc::new(FrameWake::default());
        let request = FrameRequest::new(Arc::clone(&wake));
        let stop = AtomicBool::new(false);

        request.request();
        assert!(wake.wait(&stop, false));

        // First probe sees hidden; before the re-check completes, `ShowWindow` makes
        // the window presentable. `sweep_window` must re-arm the worker.
        let calls = Cell::new(0usize);
        let outcome = sweep_window(&request, || {
            let index = calls.get();
            calls.set(index + 1);
            if index == 0 {
                WindowPresentation::HiddenOrMinimized
            } else {
                WindowPresentation::Presentable
            }
        });
        assert_eq!(outcome, SweepOutcome::Idle);
        assert_eq!(request.state.load(Ordering::Acquire), PENDING);
        assert!(*wake.pending.lock().unwrap());
        assert!(wake.wait(&stop, false));
        assert_eq!(
            sweep_window(&request, || WindowPresentation::Presentable),
            SweepOutcome::Redraw
        );
    }

    #[test]
    fn destroyed_window_is_marked_for_removal() {
        let wake = Arc::new(FrameWake::default());
        let request = FrameRequest::new(wake);
        request.request();
        assert_eq!(
            sweep_window(&request, || WindowPresentation::Destroyed),
            SweepOutcome::Remove
        );
    }

    #[test]
    fn stop_wakes_sleeping_worker() {
        let wake = Arc::new(FrameWake::default());
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let worker = {
            let wake = Arc::clone(&wake);
            let stop = Arc::clone(&stop);
            thread::spawn(move || {
                tx.send(wake.wait(&stop, false)).unwrap();
            })
        };

        assert!(matches!(
            rx.recv_timeout(Duration::from_millis(20)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        stop.store(true, Ordering::Release);
        wake.request();
        assert!(!rx.recv_timeout(Duration::from_secs(2)).unwrap());
        worker.join().unwrap();
    }

    #[test]
    fn vsync_pacer_draws_immediately_from_idle_and_paces_continuous_frames() {
        let wait_calls = Cell::new(0usize);
        let mut pacer = VSyncPacer::new(Duration::ZERO, || {
            wait_calls.set(wait_calls.get() + 1);
            thread::sleep(VSYNC_INTERVAL_THRESHOLD * 2);
            true
        });

        // First wake from idle skips DwmFlush.
        assert!(!pacer.pace());
        assert_eq!(wait_calls.get(), 0);

        // Immediate follow-up frame uses VSync wait.
        assert!(pacer.pace());
        assert_eq!(wait_calls.get(), 1);
    }

    #[test]
    fn vsync_pacer_falls_back_when_compositor_wait_fails() {
        let mut pacer = VSyncPacer::new(Duration::ZERO, || {
            thread::sleep(VSYNC_INTERVAL_THRESHOLD * 2);
            false
        });
        assert!(!pacer.pace());
        assert!(!pacer.pace());
    }

    #[test]
    fn duration_from_ratio_handles_qpc_refresh_rates_and_zero() {
        // 10 MHz QPC at 60Hz (~166,667 ticks) -> 16,666us
        assert_eq!(
            duration_from_ratio(166_667, 10_000_000),
            Some(Duration::from_micros(16_666))
        );
        // 60Hz rateRefresh (denominator 1, numerator 60) -> 16,666us
        assert_eq!(duration_from_ratio(1, 60), Some(DEFAULT_VSYNC_INTERVAL));
        // 144Hz rateRefresh
        assert_eq!(
            duration_from_ratio(1, 144),
            Some(Duration::from_micros(6_944))
        );
        // Zero ticks_per_second / zero counts never panic.
        assert_eq!(duration_from_ratio(1, 0), None);
        assert_eq!(duration_from_ratio(0, 60), None);
    }
}
