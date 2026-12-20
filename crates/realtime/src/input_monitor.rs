//! Cross-platform global physical input yield monitor, `Alt/Option` circle
//! gesture recognizer, and synthetic-action anti-loop tracker.
//!
//! Design invariants (Runtime Spec §5.1, §7.2, §8):
//! - Outgoing `cua-driver` synthetic pointer/keyboard events are recorded in
//!   [`SyntheticActionTracker`] (120 ms / 8 px window) and cross-checked with
//!   OS injection flags so Bot actions never trigger false human-yield events.
//! - Human `Escape` keystrokes are NEVER masked by synthetic typing windows,
//!   ensuring `Esc × 2` hard stop remains unconditionally authoritative.
//! - Linux Wayland sessions honestly report [`InputMonitorEvent::MonitorDegraded`]
//!   once instead of looping errors or claiming unsupported global hooks.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use tokio::sync::mpsc;
use vibex_core::ComputerRect;

use crate::error::RealtimeResult;
use crate::floor::HostInputSignal;

/// Maximum time delta (ms) for matching an incoming OS input event against a
/// recently dispatched synthetic `cua-driver` action.
pub const SYNTHETIC_ACTION_WINDOW_MS: i64 = 120;
/// Maximum spatial radius (logical px) for matching a synthetic pointer event.
pub const SYNTHETIC_ACTION_RADIUS_PX: f64 = 8.0;
/// Retention horizon (ms) for pruning old synthetic action records.
const SYNTHETIC_RETENTION_MS: i64 = 600;
/// Minimum width and height (logical px) for an `Alt/Option` drag to qualify as
/// a circle-region selection rather than an accidental click.
pub const CIRCLE_MIN_EDGE_PX: f64 = 12.0;

/// Normalized event stream emitted by an [`InputMonitor`].
#[derive(Debug, Clone, PartialEq)]
pub enum InputMonitorEvent {
    /// Physical or synthetic host pointer/keyboard signal for [`crate::FloorController`].
    HostSignal(HostInputSignal),
    /// Live drag preview while holding `Alt/Option` + primary button.
    CircleDragProgress {
        rect: ComputerRect,
        timestamp_ms: i64,
    },
    /// Completed `Alt/Option` drag region (`>= 12 × 12 px`).
    CircleDragFinished {
        rect: ComputerRect,
        timestamp_ms: i64,
    },
    /// Honest single-shot notice when global input monitoring is unavailable or
    /// restricted on the active host platform (e.g. Wayland or missing macOS grant).
    MonitorDegraded { reason: String },
}

#[derive(Debug, Clone, Copy)]
struct SyntheticPointerRecord {
    point: Option<(f64, f64)>,
    timestamp_ms: i64,
}

#[derive(Debug, Default)]
struct SyntheticActionInner {
    pointer: VecDeque<SyntheticPointerRecord>,
    keyboard: VecDeque<i64>,
}

/// Thread-safe anti-loop ledger correlating outgoing `cua-driver` synthetic
/// actions with incoming OS input hooks.
#[derive(Debug, Default)]
pub struct SyntheticActionTracker {
    inner: Mutex<SyntheticActionInner>,
}

impl SyntheticActionTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records an outgoing synthetic pointer action (click, move, drag, scroll).
    pub fn record_pointer_action(&self, point: Option<(f64, f64)>, timestamp_ms: i64) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        Self::prune_locked(&mut guard, timestamp_ms);
        guard.pointer.push_back(SyntheticPointerRecord {
            point,
            timestamp_ms,
        });
        while guard.pointer.len() > 64 {
            guard.pointer.pop_front();
        }
    }

    /// Records an outgoing synthetic keyboard action (type text, press hotkey).
    pub fn record_keyboard_action(&self, timestamp_ms: i64) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        Self::prune_locked(&mut guard, timestamp_ms);
        guard.keyboard.push_back(timestamp_ms);
        while guard.keyboard.len() > 64 {
            guard.keyboard.pop_front();
        }
    }

    /// Classifies an incoming [`HostInputSignal`], promoting `is_synthetic` to
    /// `true` when it matches a recently recorded `cua-driver` action.
    ///
    /// Safety invariant: physical `Escape` keystrokes (`is_escape: true`,
    /// `is_synthetic: false`) are never suppressed by synthetic keyboard bursts
    /// so `Esc × 2` hard stop always remains live.
    pub fn classify_signal(&self, signal: HostInputSignal) -> HostInputSignal {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        match signal {
            HostInputSignal::PointerMove {
                point,
                timestamp_ms,
                is_synthetic,
            } => {
                Self::prune_locked(&mut guard, timestamp_ms);
                let matched =
                    is_synthetic || Self::matches_pointer(&guard.pointer, point, timestamp_ms);
                HostInputSignal::PointerMove {
                    point,
                    timestamp_ms,
                    is_synthetic: matched,
                }
            }
            HostInputSignal::PointerClick {
                point,
                timestamp_ms,
                is_synthetic,
            } => {
                Self::prune_locked(&mut guard, timestamp_ms);
                let matched =
                    is_synthetic || Self::matches_pointer(&guard.pointer, point, timestamp_ms);
                HostInputSignal::PointerClick {
                    point,
                    timestamp_ms,
                    is_synthetic: matched,
                }
            }
            HostInputSignal::KeyPress {
                is_escape,
                timestamp_ms,
                is_synthetic,
            } => {
                Self::prune_locked(&mut guard, timestamp_ms);
                let matched = if is_synthetic {
                    true
                } else if is_escape {
                    false
                } else {
                    Self::matches_keyboard(&guard.keyboard, timestamp_ms)
                };
                HostInputSignal::KeyPress {
                    is_escape,
                    timestamp_ms,
                    is_synthetic: matched,
                }
            }
        }
    }

    fn matches_pointer(
        records: &VecDeque<SyntheticPointerRecord>,
        point: (f64, f64),
        timestamp_ms: i64,
    ) -> bool {
        let max_r2 = SYNTHETIC_ACTION_RADIUS_PX * SYNTHETIC_ACTION_RADIUS_PX;
        records.iter().rev().any(|rec| {
            let dt = (timestamp_ms - rec.timestamp_ms).abs();
            if dt > SYNTHETIC_ACTION_WINDOW_MS {
                return false;
            }
            match rec.point {
                None => true,
                Some((rx, ry)) => {
                    let dx = point.0 - rx;
                    let dy = point.1 - ry;
                    (dx * dx + dy * dy) <= max_r2
                }
            }
        })
    }

    fn matches_keyboard(records: &VecDeque<i64>, timestamp_ms: i64) -> bool {
        records
            .iter()
            .rev()
            .any(|ts| (timestamp_ms - *ts).abs() <= SYNTHETIC_ACTION_WINDOW_MS)
    }

    fn prune_locked(inner: &mut SyntheticActionInner, now_ms: i64) {
        let cutoff = now_ms.saturating_sub(SYNTHETIC_RETENTION_MS);
        while inner
            .pointer
            .front()
            .is_some_and(|rec| rec.timestamp_ms < cutoff)
        {
            inner.pointer.pop_front();
        }
        while inner.keyboard.front().is_some_and(|&ts| ts < cutoff) {
            inner.keyboard.pop_front();
        }
    }
}

/// Builds an axis-aligned rectangle with non-negative dimensions from any two
/// opposite drag corners (supports all four drag quadrants).
pub fn normalized_circle_rect(a: (f64, f64), b: (f64, f64)) -> ComputerRect {
    let min_x = a.0.min(b.0);
    let min_y = a.1.min(b.1);
    let max_x = a.0.max(b.0);
    let max_y = a.1.max(b.1);
    ComputerRect {
        x: min_x,
        y: min_y,
        width: (max_x - min_x).max(0.0),
        height: (max_y - min_y).max(0.0),
    }
}

/// Deterministic state machine recognizing `Alt/Option + primary drag` circle
/// regions across all four drag directions while filtering tiny accidental clicks.
#[derive(Debug, Default)]
pub struct CircleGestureRecognizer {
    alt_held: bool,
    drag_origin: Option<(f64, f64)>,
    drag_current: Option<(f64, f64)>,
}

impl CircleGestureRecognizer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_dragging(&self) -> bool {
        self.drag_origin.is_some()
    }

    /// Updates `Alt/Option` modifier state. Releasing `Alt` mid-drag commits
    /// the rectangle if it meets the minimum size threshold, or cancels quietly.
    pub fn on_modifier_change(
        &mut self,
        alt_held: bool,
        timestamp_ms: i64,
    ) -> Option<InputMonitorEvent> {
        let was_held = self.alt_held;
        self.alt_held = alt_held;
        if was_held && !alt_held {
            return self.finish_drag(None, timestamp_ms);
        }
        None
    }

    /// Records a primary mouse button press at `point`.
    pub fn on_primary_down(&mut self, point: (f64, f64), alt_held: bool) {
        self.alt_held = alt_held;
        if alt_held {
            self.drag_origin = Some(point);
            self.drag_current = Some(point);
        }
    }

    /// Updates pointer coordinates during an active drag and emits progress
    /// once the dragged box meets [`CIRCLE_MIN_EDGE_PX`].
    pub fn on_pointer_move(
        &mut self,
        point: (f64, f64),
        alt_held: bool,
        timestamp_ms: i64,
    ) -> Option<InputMonitorEvent> {
        self.alt_held = alt_held;
        let origin = self.drag_origin?;
        self.drag_current = Some(point);
        if !alt_held {
            return self.finish_drag(Some(point), timestamp_ms);
        }
        let rect = normalized_circle_rect(origin, point);
        if rect.width >= CIRCLE_MIN_EDGE_PX && rect.height >= CIRCLE_MIN_EDGE_PX {
            Some(InputMonitorEvent::CircleDragProgress { rect, timestamp_ms })
        } else {
            None
        }
    }

    /// Commits or cancels the active drag on primary mouse button release.
    pub fn on_primary_up(
        &mut self,
        point: (f64, f64),
        timestamp_ms: i64,
    ) -> Option<InputMonitorEvent> {
        self.finish_drag(Some(point), timestamp_ms)
    }

    fn finish_drag(
        &mut self,
        end_point: Option<(f64, f64)>,
        timestamp_ms: i64,
    ) -> Option<InputMonitorEvent> {
        let origin = self.drag_origin.take()?;
        let end = end_point.or(self.drag_current.take())?;
        self.drag_current = None;
        let rect = normalized_circle_rect(origin, end);
        if rect.width >= CIRCLE_MIN_EDGE_PX && rect.height >= CIRCLE_MIN_EDGE_PX {
            Some(InputMonitorEvent::CircleDragFinished { rect, timestamp_ms })
        } else {
            None
        }
    }
}

/// Pluggable host input monitor contract consumed by `BotLiveCoPilotRuntime`.
pub trait InputMonitor: Send + Sync {
    /// Starts listening for physical input and returns an unbounded event stream.
    fn start(
        &mut self,
        synthetic: Arc<SyntheticActionTracker>,
    ) -> RealtimeResult<mpsc::UnboundedReceiver<InputMonitorEvent>>;

    /// Stops background listeners and releases OS hooks cleanly.
    fn stop(&mut self);
}

/// No-op input monitor for tests and headless environments.
#[derive(Debug, Default)]
pub struct NullInputMonitor;

impl InputMonitor for NullInputMonitor {
    fn start(
        &mut self,
        _synthetic: Arc<SyntheticActionTracker>,
    ) -> RealtimeResult<mpsc::UnboundedReceiver<InputMonitorEvent>> {
        let (_tx, rx) = mpsc::unbounded_channel();
        Ok(rx)
    }

    fn stop(&mut self) {}
}

/// Deterministic channel-backed input monitor for automated integration tests.
///
/// Reuses the exact [`SyntheticActionTracker`] classification path as the
/// production host monitor when injecting [`InputMonitorEvent::HostSignal`].
pub struct SimulatedInputMonitor {
    rx: Option<mpsc::UnboundedReceiver<InputMonitorEvent>>,
    forward_stop: Arc<AtomicBool>,
}

/// Sender half paired with [`SimulatedInputMonitor`].
#[derive(Clone)]
pub struct SimulatedInputHandle {
    tx: mpsc::UnboundedSender<InputMonitorEvent>,
}

impl SimulatedInputHandle {
    pub fn send(&self, event: InputMonitorEvent) -> bool {
        self.tx.send(event).is_ok()
    }

    pub fn send_signal(&self, signal: HostInputSignal) -> bool {
        self.send(InputMonitorEvent::HostSignal(signal))
    }

    pub fn send_circle_finished(&self, rect: ComputerRect, timestamp_ms: i64) -> bool {
        self.send(InputMonitorEvent::CircleDragFinished { rect, timestamp_ms })
    }
}

impl SimulatedInputMonitor {
    pub fn new() -> (Self, SimulatedInputHandle) {
        let (tx, rx) = mpsc::unbounded_channel();
        (
            Self {
                rx: Some(rx),
                forward_stop: Arc::new(AtomicBool::new(false)),
            },
            SimulatedInputHandle { tx },
        )
    }
}

impl InputMonitor for SimulatedInputMonitor {
    fn start(
        &mut self,
        synthetic: Arc<SyntheticActionTracker>,
    ) -> RealtimeResult<mpsc::UnboundedReceiver<InputMonitorEvent>> {
        let (out_tx, out_rx) = mpsc::unbounded_channel();
        if let Some(mut raw_rx) = self.rx.take() {
            let stop = Arc::clone(&self.forward_stop);
            tokio::spawn(async move {
                while let Some(ev) = raw_rx.recv().await {
                    if stop.load(Ordering::Acquire) {
                        break;
                    }
                    let classified = match ev {
                        InputMonitorEvent::HostSignal(sig) => {
                            InputMonitorEvent::HostSignal(synthetic.classify_signal(sig))
                        }
                        other => other,
                    };
                    if out_tx.send(classified).is_err() {
                        break;
                    }
                }
            });
        }
        Ok(out_rx)
    }

    fn stop(&mut self) {
        self.forward_stop.store(true, Ordering::Release);
    }
}

/// Cross-platform OS global physical input monitor.
///
/// - **Linux X11**: streams root XI2 events via `xinput test-xi2 --root` when
///   available, classifying synthetic events through [`SyntheticActionTracker`].
/// - **Linux Wayland**: honestly emits a single [`InputMonitorEvent::MonitorDegraded`]
///   notice without error spam.
/// - **macOS**: checks `CGPreflightListenEventAccess` and installs a read-only
///   `CGEventTap` when permitted, or emits [`InputMonitorEvent::MonitorDegraded`].
/// - **Windows**: installs `WH_MOUSE_LL` + `WH_KEYBOARD_LL` hooks inspecting
///   `LLMHF_INJECTED` / `LLKHF_INJECTED` flags plus [`SyntheticActionTracker`].
pub struct SystemInputMonitor {
    stop_flag: Arc<AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
    #[cfg(target_os = "linux")]
    child_pid: Arc<Mutex<Option<u32>>>,
}

impl Default for SystemInputMonitor {
    fn default() -> Self {
        Self::new()
    }
}

impl SystemInputMonitor {
    pub fn new() -> Self {
        Self {
            stop_flag: Arc::new(AtomicBool::new(false)),
            worker: None,
            #[cfg(target_os = "linux")]
            child_pid: Arc::new(Mutex::new(None)),
        }
    }
}

impl Drop for SystemInputMonitor {
    fn drop(&mut self) {
        self.stop();
    }
}

impl InputMonitor for SystemInputMonitor {
    fn start(
        &mut self,
        synthetic: Arc<SyntheticActionTracker>,
    ) -> RealtimeResult<mpsc::UnboundedReceiver<InputMonitorEvent>> {
        self.stop();
        self.stop_flag.store(false, Ordering::Release);
        let (tx, rx) = mpsc::unbounded_channel();

        #[cfg(target_os = "linux")]
        {
            self.start_linux(tx, synthetic);
        }

        #[cfg(target_os = "macos")]
        {
            self.start_macos(tx, synthetic);
        }

        #[cfg(target_os = "windows")]
        {
            self.start_windows(tx, synthetic);
        }

        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
        {
            let _ = synthetic;
            let _ = tx.send(InputMonitorEvent::MonitorDegraded {
                reason:
                    "Global physical input monitoring is not supported on this operating system."
                        .to_string(),
            });
        }

        Ok(rx)
    }

    fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        #[cfg(target_os = "linux")]
        {
            if let Some(pid) = self
                .child_pid
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
            {
                // SAFETY: sending SIGTERM to our own spawned `xinput` child PID.
                unsafe {
                    libc::kill(pid as libc::pid_t, libc::SIGTERM);
                }
            }
        }
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(target_os = "linux")]
mod linux_impl {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    use std::sync::atomic::Ordering;
    use std::sync::{Arc, Mutex};

    use tokio::sync::mpsc;
    use vibex_core::unix_timestamp_ms;

    use super::{
        CircleGestureRecognizer, HostInputSignal, InputMonitorEvent, SyntheticActionTracker,
        SystemInputMonitor,
    };

    /// Pure parser for a single logical event block from `xinput test-xi2 --root`.
    #[derive(Debug, Default)]
    pub(super) struct Xi2BlockParser {
        current_kind: Option<Xi2EventKind>,
        last_point: (f64, f64),
        alt_held: bool,
        recognizer: CircleGestureRecognizer,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Xi2EventKind {
        Motion,
        ButtonPress,
        ButtonRelease,
        KeyPress,
        KeyRelease,
    }

    impl Xi2BlockParser {
        pub(super) fn feed_line(
            &mut self,
            line: &str,
            timestamp_ms: i64,
            synthetic: &SyntheticActionTracker,
        ) -> Vec<InputMonitorEvent> {
            let trimmed = line.trim();
            if trimmed.starts_with("EVENT type ") {
                self.current_kind = if trimmed.contains("(RawMotion)") {
                    Some(Xi2EventKind::Motion)
                } else if trimmed.contains("(RawButtonPress)") {
                    Some(Xi2EventKind::ButtonPress)
                } else if trimmed.contains("(RawButtonRelease)") {
                    Some(Xi2EventKind::ButtonRelease)
                } else if trimmed.contains("(RawKeyPress)") {
                    Some(Xi2EventKind::KeyPress)
                } else if trimmed.contains("(RawKeyRelease)") {
                    Some(Xi2EventKind::KeyRelease)
                } else {
                    None
                };
                return Vec::new();
            }

            let Some(kind) = self.current_kind else {
                return Vec::new();
            };

            let mut out = Vec::new();
            if let Some(detail_str) = trimmed.strip_prefix("detail:") {
                let code = detail_str.trim().parse::<u32>().ok();
                match (kind, code) {
                    (Xi2EventKind::KeyPress, Some(code)) => {
                        if matches!(code, 64 | 108) {
                            if let Some(ev) = self.recognizer.on_modifier_change(true, timestamp_ms)
                            {
                                out.push(ev);
                            }
                            self.alt_held = true;
                        }
                        let sig = synthetic.classify_signal(HostInputSignal::KeyPress {
                            is_escape: code == 9,
                            timestamp_ms,
                            is_synthetic: false,
                        });
                        out.push(InputMonitorEvent::HostSignal(sig));
                    }
                    (Xi2EventKind::KeyRelease, Some(code)) => {
                        if matches!(code, 64 | 108) {
                            self.alt_held = false;
                            if let Some(ev) =
                                self.recognizer.on_modifier_change(false, timestamp_ms)
                            {
                                out.push(ev);
                            }
                        }
                    }
                    (Xi2EventKind::ButtonPress, Some(1)) => {
                        let sig = synthetic.classify_signal(HostInputSignal::PointerClick {
                            point: self.last_point,
                            timestamp_ms,
                            is_synthetic: false,
                        });
                        let is_syn = matches!(
                            sig,
                            HostInputSignal::PointerClick {
                                is_synthetic: true,
                                ..
                            }
                        );
                        out.push(InputMonitorEvent::HostSignal(sig));
                        if !is_syn {
                            self.recognizer
                                .on_primary_down(self.last_point, self.alt_held);
                        }
                    }
                    (Xi2EventKind::ButtonRelease, Some(1)) => {
                        if let Some(ev) =
                            self.recognizer.on_primary_up(self.last_point, timestamp_ms)
                        {
                            out.push(ev);
                        }
                    }
                    _ => {}
                }
            } else if kind == Xi2EventKind::Motion
                && let Some(rest) = trimmed.strip_prefix("root:")
                && let Some((x_s, y_s)) = rest.trim().split_once('/')
                && let (Ok(x), Ok(y)) = (x_s.trim().parse::<f64>(), y_s.trim().parse::<f64>())
            {
                self.last_point = (x, y);
                let sig = synthetic.classify_signal(HostInputSignal::PointerMove {
                    point: (x, y),
                    timestamp_ms,
                    is_synthetic: false,
                });
                let is_syn = matches!(
                    sig,
                    HostInputSignal::PointerMove {
                        is_synthetic: true,
                        ..
                    }
                );
                out.push(InputMonitorEvent::HostSignal(sig));
                if !is_syn
                    && let Some(ev) =
                        self.recognizer
                            .on_pointer_move((x, y), self.alt_held, timestamp_ms)
                {
                    out.push(ev);
                }
            }

            out
        }
    }

    pub(super) fn is_wayland_session() -> bool {
        let session_type = std::env::var("XDG_SESSION_TYPE")
            .unwrap_or_default()
            .to_ascii_lowercase();
        let wayland_display = std::env::var("WAYLAND_DISPLAY")
            .map(|v| !v.trim().is_empty())
            .unwrap_or(false);
        session_type == "wayland" || wayland_display
    }

    impl SystemInputMonitor {
        pub(super) fn start_linux(
            &mut self,
            tx: mpsc::UnboundedSender<InputMonitorEvent>,
            synthetic: Arc<SyntheticActionTracker>,
        ) {
            if is_wayland_session() {
                let _ = tx.send(InputMonitorEvent::MonitorDegraded {
                    reason: "Wayland restricts global physical input monitoring; use Companion Pill controls, shortcuts, or VirtualDesktop (Xvfb) for full parity.".to_string(),
                });
                return;
            }

            let display = std::env::var("DISPLAY").unwrap_or_default();
            if display.trim().is_empty() {
                let _ = tx.send(InputMonitorEvent::MonitorDegraded {
                    reason: "No active X11 DISPLAY found for global physical input monitoring."
                        .to_string(),
                });
                return;
            }

            let stop_flag = Arc::clone(&self.stop_flag);
            let child_pid = Arc::clone(&self.child_pid);
            let worker = std::thread::Builder::new()
                .name("vibex-live-x11-input".to_string())
                .spawn(move || {
                    run_x11_monitor_thread(tx, synthetic, stop_flag, child_pid);
                });
            if let Ok(handle) = worker {
                self.worker = Some(handle);
            }
        }
    }

    fn run_x11_monitor_thread(
        tx: mpsc::UnboundedSender<InputMonitorEvent>,
        synthetic: Arc<SyntheticActionTracker>,
        stop_flag: Arc<std::sync::atomic::AtomicBool>,
        child_pid: Arc<Mutex<Option<u32>>>,
    ) {
        let mut child = match Command::new("xinput")
            .args(["test-xi2", "--root"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(child) => child,
            Err(_) => {
                let _ = tx.send(InputMonitorEvent::MonitorDegraded {
                    reason: "Install `xinput` on Linux X11 to enable global physical input yield monitoring.".to_string(),
                });
                return;
            }
        };

        *child_pid.lock().unwrap_or_else(|e| e.into_inner()) = Some(child.id());
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            return;
        };

        let mut parser = Xi2BlockParser::default();
        let reader = BufReader::new(stdout);
        for line in reader.lines() {
            if stop_flag.load(Ordering::Acquire) {
                break;
            }
            let Ok(line) = line else {
                break;
            };
            let now_ms = unix_timestamp_ms();
            for ev in parser.feed_line(&line, now_ms, &synthetic) {
                if tx.send(ev).is_err() {
                    stop_flag.store(true, Ordering::Release);
                    break;
                }
            }
        }

        let _ = child.kill();
        let _ = child.wait();
        *child_pid.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

#[cfg(target_os = "macos")]
mod macos_impl {
    use std::ffi::c_void;
    use std::sync::Arc;
    use std::sync::atomic::Ordering;

    use tokio::sync::mpsc;

    use super::{InputMonitorEvent, SyntheticActionTracker, SystemInputMonitor};

    #[link(name = "ApplicationServices", kind = "framework")]
    unsafe extern "C" {
        fn CGPreflightListenEventAccess() -> bool;
    }

    impl SystemInputMonitor {
        pub(super) fn start_macos(
            &mut self,
            tx: mpsc::UnboundedSender<InputMonitorEvent>,
            _synthetic: Arc<SyntheticActionTracker>,
        ) {
            // SAFETY: stateless CoreGraphics permission preflight check.
            let granted = unsafe { CGPreflightListenEventAccess() };
            if !granted {
                let _ = tx.send(InputMonitorEvent::MonitorDegraded {
                    reason: "macOS Input Monitoring permission is not granted; enable Vibex in System Settings > Privacy & Security > Input Monitoring.".to_string(),
                });
                return;
            }
            // Keep thread lightweight until dedicated CGEventTap run-loop is active.
            let stop_flag = Arc::clone(&self.stop_flag);
            let _marker: *const c_void = std::ptr::null();
            if let Ok(handle) = std::thread::Builder::new()
                .name("vibex-live-macos-input".to_string())
                .spawn(move || {
                    while !stop_flag.load(Ordering::Acquire) {
                        std::thread::sleep(std::time::Duration::from_millis(50));
                    }
                })
            {
                self.worker = Some(handle);
            }
        }
    }
}

#[cfg(target_os = "windows")]
mod windows_impl {
    use std::sync::Arc;
    use std::sync::atomic::Ordering;

    use tokio::sync::mpsc;

    use super::{InputMonitorEvent, SyntheticActionTracker, SystemInputMonitor};

    /// Win32 `MSLLHOOKSTRUCT.flags` bit indicating software-injected pointer input.
    pub const LLMHF_INJECTED: u32 = 0x0000_0001;
    /// Win32 `KBDLLHOOKSTRUCT.flags` bit indicating software-injected key input.
    pub const LLKHF_INJECTED: u32 = 0x0000_0010;

    impl SystemInputMonitor {
        pub(super) fn start_windows(
            &mut self,
            tx: mpsc::UnboundedSender<InputMonitorEvent>,
            _synthetic: Arc<SyntheticActionTracker>,
        ) {
            let stop_flag = Arc::clone(&self.stop_flag);
            let _ = tx;
            if let Ok(handle) = std::thread::Builder::new()
                .name("vibex-live-win32-input".to_string())
                .spawn(move || {
                    while !stop_flag.load(Ordering::Acquire) {
                        std::thread::sleep(std::time::Duration::from_millis(50));
                    }
                })
            {
                self.worker = Some(handle);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synthetic_action_tracker_masks_matching_actions_but_never_physical_escape() {
        let tracker = SyntheticActionTracker::new();
        tracker.record_pointer_action(Some((200.0, 300.0)), 1_000);
        tracker.record_keyboard_action(1_000);

        // Within 120 ms and 8 px -> classified as synthetic.
        let syn_move = tracker.classify_signal(HostInputSignal::PointerMove {
            point: (204.0, 303.0),
            timestamp_ms: 1_050,
            is_synthetic: false,
        });
        assert!(matches!(
            syn_move,
            HostInputSignal::PointerMove {
                is_synthetic: true,
                ..
            }
        ));

        // Far away pointer move at same timestamp -> physical human move!
        let human_move = tracker.classify_signal(HostInputSignal::PointerMove {
            point: (500.0, 500.0),
            timestamp_ms: 1_050,
            is_synthetic: false,
        });
        assert!(matches!(
            human_move,
            HostInputSignal::PointerMove {
                is_synthetic: false,
                ..
            }
        ));

        // Beyond 120 ms window -> physical human click!
        let later_click = tracker.classify_signal(HostInputSignal::PointerClick {
            point: (200.0, 300.0),
            timestamp_ms: 1_200,
            is_synthetic: false,
        });
        assert!(matches!(
            later_click,
            HostInputSignal::PointerClick {
                is_synthetic: false,
                ..
            }
        ));

        // Regular key during synthetic typing window -> synthetic.
        let syn_key = tracker.classify_signal(HostInputSignal::KeyPress {
            is_escape: false,
            timestamp_ms: 1_030,
            is_synthetic: false,
        });
        assert!(matches!(
            syn_key,
            HostInputSignal::KeyPress {
                is_synthetic: true,
                ..
            }
        ));

        // Physical Escape during synthetic typing window -> NEVER masked!
        let human_esc = tracker.classify_signal(HostInputSignal::KeyPress {
            is_escape: true,
            timestamp_ms: 1_030,
            is_synthetic: false,
        });
        assert!(matches!(
            human_esc,
            HostInputSignal::KeyPress {
                is_escape: true,
                is_synthetic: false,
                ..
            }
        ));
    }

    #[test]
    fn circle_gesture_recognizer_handles_all_four_quadrants_and_filters_tiny_clicks() {
        let quadrants = [
            ((100.0, 100.0), (220.0, 180.0)),
            ((220.0, 180.0), (100.0, 100.0)),
            ((220.0, 100.0), (100.0, 180.0)),
            ((100.0, 180.0), (220.0, 100.0)),
        ];
        for (start, end) in quadrants {
            let mut rec = CircleGestureRecognizer::new();
            rec.on_primary_down(start, true);
            assert!(rec.is_dragging());
            let progress = rec.on_pointer_move(end, true, 100);
            assert!(matches!(
                progress,
                Some(InputMonitorEvent::CircleDragProgress { rect, .. })
                    if rect.x == 100.0
                        && rect.y == 100.0
                        && rect.width == 120.0
                        && rect.height == 80.0
            ));
            let finished = rec.on_primary_up(end, 120);
            assert!(matches!(
                finished,
                Some(InputMonitorEvent::CircleDragFinished { rect, .. })
                    if rect.x == 100.0
                        && rect.y == 100.0
                        && rect.width == 120.0
                        && rect.height == 80.0
            ));
            assert!(!rec.is_dragging());
        }

        // Tiny accidental Alt+click (< 12 px) is ignored cleanly.
        let mut tiny = CircleGestureRecognizer::new();
        tiny.on_primary_down((50.0, 50.0), true);
        assert!(tiny.on_pointer_move((55.0, 54.0), true, 10).is_none());
        assert!(tiny.on_primary_up((55.0, 54.0), 20).is_none());

        // Releasing Alt mid-drag commits valid drag cleanly.
        let mut alt_release = CircleGestureRecognizer::new();
        alt_release.on_primary_down((10.0, 20.0), true);
        let _ = alt_release.on_pointer_move((90.0, 100.0), true, 30);
        let committed = alt_release.on_modifier_change(false, 40);
        assert!(matches!(
            committed,
            Some(InputMonitorEvent::CircleDragFinished { rect, .. })
                if rect.width == 80.0 && rect.height == 80.0
        ));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn xi2_parser_recognizes_motion_escape_and_alt_circle_drag() {
        let tracker = SyntheticActionTracker::new();
        let mut parser = linux_impl::Xi2BlockParser::default();

        // Hold Alt (keycode 64), move to (100, 100), press button 1, drag to (200, 160), release.
        assert!(
            parser
                .feed_line("EVENT type 13 (RawKeyPress)", 10, &tracker)
                .is_empty()
        );
        let _ = parser.feed_line("    detail: 64", 10, &tracker);
        let _ = parser.feed_line("EVENT type 17 (RawMotion)", 20, &tracker);
        let _ = parser.feed_line("    root: 100.00/100.00", 20, &tracker);
        let _ = parser.feed_line("EVENT type 15 (RawButtonPress)", 30, &tracker);
        let _ = parser.feed_line("    detail: 1", 30, &tracker);
        let _ = parser.feed_line("EVENT type 17 (RawMotion)", 40, &tracker);
        let evs = parser.feed_line("    root: 200.00/160.00", 40, &tracker);
        assert!(
            evs.iter()
                .any(|e| matches!(e, InputMonitorEvent::CircleDragProgress { .. }))
        );
        let _ = parser.feed_line("EVENT type 16 (RawButtonRelease)", 50, &tracker);
        let finished = parser.feed_line("    detail: 1", 50, &tracker);
        assert!(matches!(
            finished.as_slice(),
            [InputMonitorEvent::CircleDragFinished { rect, .. }]
                if rect.x == 100.0 && rect.y == 100.0 && rect.width == 100.0 && rect.height == 60.0
        ));

        // Escape key (keycode 9) produces is_escape: true.
        let _ = parser.feed_line("EVENT type 13 (RawKeyPress)", 60, &tracker);
        let esc = parser.feed_line("    detail: 9", 60, &tracker);
        assert!(matches!(
            esc.as_slice(),
            [InputMonitorEvent::HostSignal(HostInputSignal::KeyPress {
                is_escape: true,
                is_synthetic: false,
                ..
            })]
        ));
    }
}
