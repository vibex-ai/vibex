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
#[cfg(target_os = "windows")]
use std::sync::atomic::AtomicU32;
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
    /// `Alt/Option` circle modifier pressed or released (lets the overlay briefly
    /// intercept clicks while `Alt/Option` is held so underlying apps are not clicked).
    CircleModifierChanged { alt_held: bool, timestamp_ms: i64 },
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

#[derive(Default)]
struct SimulatedInputInner {
    pending: VecDeque<InputMonitorEvent>,
    out_tx: Option<mpsc::UnboundedSender<InputMonitorEvent>>,
    synthetic: Option<Arc<SyntheticActionTracker>>,
    stopped: bool,
}

fn classify_simulated_event(
    event: InputMonitorEvent,
    synthetic: &SyntheticActionTracker,
) -> InputMonitorEvent {
    match event {
        InputMonitorEvent::HostSignal(sig) => {
            InputMonitorEvent::HostSignal(synthetic.classify_signal(sig))
        }
        other => other,
    }
}

/// Deterministic channel-backed input monitor for automated integration tests.
///
/// Reuses the exact [`SyntheticActionTracker`] classification path as the
/// production host monitor when injecting [`InputMonitorEvent::HostSignal`],
/// classifying and forwarding synchronously on send without an extra async
/// relay task hop.
pub struct SimulatedInputMonitor {
    inner: Arc<Mutex<SimulatedInputInner>>,
}

/// Sender half paired with [`SimulatedInputMonitor`].
#[derive(Clone)]
pub struct SimulatedInputHandle {
    inner: Arc<Mutex<SimulatedInputInner>>,
}

impl SimulatedInputHandle {
    pub fn send(&self, event: InputMonitorEvent) -> bool {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if guard.stopped {
            return false;
        }
        if let (Some(tx), Some(synthetic)) = (&guard.out_tx, &guard.synthetic) {
            tx.send(classify_simulated_event(event, synthetic)).is_ok()
        } else {
            guard.pending.push_back(event);
            true
        }
    }

    pub fn send_signal(&self, signal: HostInputSignal) -> bool {
        self.send(InputMonitorEvent::HostSignal(signal))
    }

    pub fn send_circle_finished(&self, rect: ComputerRect, timestamp_ms: i64) -> bool {
        self.send(InputMonitorEvent::CircleDragFinished { rect, timestamp_ms })
    }

    pub fn send_circle_progress(&self, rect: ComputerRect, timestamp_ms: i64) -> bool {
        self.send(InputMonitorEvent::CircleDragProgress { rect, timestamp_ms })
    }

    pub fn send_circle_modifier(&self, alt_held: bool, timestamp_ms: i64) -> bool {
        self.send(InputMonitorEvent::CircleModifierChanged {
            alt_held,
            timestamp_ms,
        })
    }
}

impl SimulatedInputMonitor {
    pub fn new() -> (Self, SimulatedInputHandle) {
        let inner = Arc::new(Mutex::new(SimulatedInputInner::default()));
        (
            Self {
                inner: Arc::clone(&inner),
            },
            SimulatedInputHandle { inner },
        )
    }
}

impl InputMonitor for SimulatedInputMonitor {
    fn start(
        &mut self,
        synthetic: Arc<SyntheticActionTracker>,
    ) -> RealtimeResult<mpsc::UnboundedReceiver<InputMonitorEvent>> {
        let (out_tx, out_rx) = mpsc::unbounded_channel();
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.stopped = false;
        while let Some(ev) = guard.pending.pop_front() {
            if out_tx
                .send(classify_simulated_event(ev, &synthetic))
                .is_err()
            {
                break;
            }
        }
        guard.out_tx = Some(out_tx);
        guard.synthetic = Some(synthetic);
        Ok(out_rx)
    }

    fn stop(&mut self) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.stopped = true;
        guard.out_tx = None;
        guard.synthetic = None;
        guard.pending.clear();
    }
}

/// Normalized fields extracted from one macOS CoreGraphics `CGEvent`.
#[derive(Debug, Clone, Copy)]
pub struct MacosRawEvent {
    pub event_type: u32,
    pub point: (f64, f64),
    pub flags: u64,
    pub keycode: i64,
    pub source_state_id: i64,
    pub timestamp_ms: i64,
}

/// Cross-platform pure state machine translating macOS CoreGraphics `CGEvent`
/// fields into normalized [`InputMonitorEvent`]s.
///
/// Kept outside `#[cfg(target_os = "macos")]` so injection filtering, Escape
/// detection, and `Option + drag` circle gestures stay unit-tested on every OS.
#[derive(Debug, Default)]
pub struct MacosEventDispatcher {
    alt_held: bool,
    recognizer: CircleGestureRecognizer,
}

impl MacosEventDispatcher {
    pub const CG_EVENT_LEFT_MOUSE_DOWN: u32 = 1;
    pub const CG_EVENT_LEFT_MOUSE_UP: u32 = 2;
    pub const CG_EVENT_MOUSE_MOVED: u32 = 5;
    pub const CG_EVENT_LEFT_MOUSE_DRAGGED: u32 = 6;
    pub const CG_EVENT_KEY_DOWN: u32 = 10;
    pub const CG_EVENT_FLAGS_CHANGED: u32 = 12;
    /// `kCGEventFlagMaskAlternate` (`Option` modifier key).
    pub const CG_EVENT_FLAG_MASK_ALTERNATE: u64 = 0x0008_0000;
    /// `kCGEventSourceStatePrivate` (`-1`), typically set by synthetic event posters.
    pub const CG_EVENT_SOURCE_STATE_PRIVATE: i64 = -1;
    /// macOS virtual key code for `Escape` (`kVK_Escape`).
    pub const KVK_ESCAPE: i64 = 53;

    pub fn new() -> Self {
        Self::default()
    }

    pub fn handle_event(
        &mut self,
        raw: MacosRawEvent,
        synthetic: &SyntheticActionTracker,
    ) -> Vec<InputMonitorEvent> {
        let mut out = Vec::new();
        let alt_now = (raw.flags & Self::CG_EVENT_FLAG_MASK_ALTERNATE) != 0;
        let source_private = raw.source_state_id == Self::CG_EVENT_SOURCE_STATE_PRIVATE;
        let point = raw.point;
        let timestamp_ms = raw.timestamp_ms;

        match raw.event_type {
            Self::CG_EVENT_FLAGS_CHANGED => {
                if alt_now != self.alt_held {
                    self.alt_held = alt_now;
                    out.push(InputMonitorEvent::CircleModifierChanged {
                        alt_held: alt_now,
                        timestamp_ms,
                    });
                    if let Some(ev) = self.recognizer.on_modifier_change(alt_now, timestamp_ms) {
                        out.push(ev);
                    }
                }
            }
            Self::CG_EVENT_KEY_DOWN => {
                let is_escape = raw.keycode == Self::KVK_ESCAPE;
                let sig = synthetic.classify_signal(HostInputSignal::KeyPress {
                    is_escape,
                    timestamp_ms,
                    is_synthetic: source_private && !is_escape,
                });
                out.push(InputMonitorEvent::HostSignal(sig));
            }
            Self::CG_EVENT_MOUSE_MOVED | Self::CG_EVENT_LEFT_MOUSE_DRAGGED => {
                let sig = synthetic.classify_signal(HostInputSignal::PointerMove {
                    point,
                    timestamp_ms,
                    is_synthetic: source_private,
                });
                let is_syn = matches!(
                    sig,
                    HostInputSignal::PointerMove {
                        is_synthetic: true,
                        ..
                    }
                );
                out.push(InputMonitorEvent::HostSignal(sig));
                if !is_syn {
                    self.alt_held = alt_now;
                    if let Some(ev) = self
                        .recognizer
                        .on_pointer_move(point, alt_now, timestamp_ms)
                    {
                        out.push(ev);
                    }
                }
            }
            Self::CG_EVENT_LEFT_MOUSE_DOWN => {
                let sig = synthetic.classify_signal(HostInputSignal::PointerClick {
                    point,
                    timestamp_ms,
                    is_synthetic: source_private,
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
                    self.alt_held = alt_now;
                    self.recognizer.on_primary_down(point, alt_now);
                }
            }
            Self::CG_EVENT_LEFT_MOUSE_UP => {
                if !source_private
                    && let Some(ev) = self.recognizer.on_primary_up(point, timestamp_ms)
                {
                    out.push(ev);
                }
            }
            _ => {}
        }

        out
    }
}

/// Cross-platform pure state machine translating Win32 `WH_MOUSE_LL` /
/// `WH_KEYBOARD_LL` messages into normalized [`InputMonitorEvent`]s.
///
/// Kept outside `#[cfg(target_os = "windows")]` so `LLMHF_INJECTED` /
/// `LLKHF_INJECTED` filtering, `VK_ESCAPE`, and `Alt + drag` circle gestures
/// stay unit-tested on every OS.
#[derive(Debug, Default)]
pub struct Win32EventDispatcher {
    alt_held: bool,
    recognizer: CircleGestureRecognizer,
}

impl Win32EventDispatcher {
    pub const WM_MOUSEMOVE: u32 = 0x0200;
    pub const WM_LBUTTONDOWN: u32 = 0x0201;
    pub const WM_LBUTTONUP: u32 = 0x0202;
    pub const WM_KEYDOWN: u32 = 0x0100;
    pub const WM_KEYUP: u32 = 0x0101;
    pub const WM_SYSKEYDOWN: u32 = 0x0104;
    pub const WM_SYSKEYUP: u32 = 0x0105;

    pub const VK_ESCAPE: u32 = 0x1B;
    pub const VK_MENU: u32 = 0x12;
    pub const VK_LMENU: u32 = 0xA4;
    pub const VK_RMENU: u32 = 0xA5;

    /// Win32 `MSLLHOOKSTRUCT.flags` injected bits (`LLMHF_INJECTED | LLMHF_LOWER_IL_INJECTED`).
    pub const LLMHF_INJECTED_MASK: u32 = 0x0000_0001 | 0x0000_0002;
    /// Win32 `KBDLLHOOKSTRUCT.flags` injected bits (`LLKHF_INJECTED | LLKHF_LOWER_IL_INJECTED`).
    pub const LLKHF_INJECTED_MASK: u32 = 0x0000_0010 | 0x0000_0002;

    pub fn new() -> Self {
        Self::default()
    }

    pub fn handle_mouse(
        &mut self,
        msg: u32,
        point: (f64, f64),
        flags: u32,
        timestamp_ms: i64,
        synthetic: &SyntheticActionTracker,
    ) -> Vec<InputMonitorEvent> {
        let injected = (flags & Self::LLMHF_INJECTED_MASK) != 0;
        let mut out = Vec::new();
        match msg {
            Self::WM_MOUSEMOVE => {
                let sig = synthetic.classify_signal(HostInputSignal::PointerMove {
                    point,
                    timestamp_ms,
                    is_synthetic: injected,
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
                            .on_pointer_move(point, self.alt_held, timestamp_ms)
                {
                    out.push(ev);
                }
            }
            Self::WM_LBUTTONDOWN => {
                let sig = synthetic.classify_signal(HostInputSignal::PointerClick {
                    point,
                    timestamp_ms,
                    is_synthetic: injected,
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
                    self.recognizer.on_primary_down(point, self.alt_held);
                }
            }
            Self::WM_LBUTTONUP => {
                if !injected && let Some(ev) = self.recognizer.on_primary_up(point, timestamp_ms) {
                    out.push(ev);
                }
            }
            _ => {}
        }
        out
    }

    pub fn handle_keyboard(
        &mut self,
        msg: u32,
        vk_code: u32,
        flags: u32,
        timestamp_ms: i64,
        synthetic: &SyntheticActionTracker,
    ) -> Vec<InputMonitorEvent> {
        let injected = (flags & Self::LLKHF_INJECTED_MASK) != 0;
        let is_alt = matches!(vk_code, Self::VK_MENU | Self::VK_LMENU | Self::VK_RMENU);
        let mut out = Vec::new();

        match msg {
            Self::WM_KEYDOWN | Self::WM_SYSKEYDOWN => {
                if is_alt && !injected && !self.alt_held {
                    self.alt_held = true;
                    out.push(InputMonitorEvent::CircleModifierChanged {
                        alt_held: true,
                        timestamp_ms,
                    });
                    if let Some(ev) = self.recognizer.on_modifier_change(true, timestamp_ms) {
                        out.push(ev);
                    }
                }
                let is_escape = vk_code == Self::VK_ESCAPE;
                let sig = synthetic.classify_signal(HostInputSignal::KeyPress {
                    is_escape,
                    timestamp_ms,
                    is_synthetic: injected,
                });
                out.push(InputMonitorEvent::HostSignal(sig));
            }
            Self::WM_KEYUP | Self::WM_SYSKEYUP if is_alt && !injected => {
                if self.alt_held {
                    self.alt_held = false;
                    out.push(InputMonitorEvent::CircleModifierChanged {
                        alt_held: false,
                        timestamp_ms,
                    });
                }
                if let Some(ev) = self.recognizer.on_modifier_change(false, timestamp_ms) {
                    out.push(ev);
                }
            }
            _ => {}
        }
        out
    }
}

/// Cross-platform OS global physical input monitor.
///
/// - **Linux X11**: streams root XI2 events via `xinput test-xi2 --root` when
///   available, classifying synthetic events through [`SyntheticActionTracker`].
/// - **Linux Wayland**: honestly emits a single [`InputMonitorEvent::MonitorDegraded`]
///   notice without error spam.
/// - **macOS**: checks `CGPreflightListenEventAccess` and installs a read-only
///   `CGEventTap` (`kCGEventTapOptionListenOnly`) on a dedicated `CFRunLoop`,
///   or emits [`InputMonitorEvent::MonitorDegraded`].
/// - **Windows**: installs `WH_MOUSE_LL` + `WH_KEYBOARD_LL` hooks inspecting
///   `LLMHF_INJECTED` / `LLKHF_INJECTED` flags plus [`SyntheticActionTracker`].
pub struct SystemInputMonitor {
    stop_flag: Arc<AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
    #[cfg(target_os = "linux")]
    child_pid: Arc<Mutex<Option<u32>>>,
    #[cfg(target_os = "macos")]
    run_loop_ptr: Arc<Mutex<usize>>,
    #[cfg(target_os = "windows")]
    hook_thread_id: Arc<AtomicU32>,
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
            #[cfg(target_os = "macos")]
            run_loop_ptr: Arc::new(Mutex::new(0)),
            #[cfg(target_os = "windows")]
            hook_thread_id: Arc::new(AtomicU32::new(0)),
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
        #[cfg(target_os = "macos")]
        {
            macos_impl::stop_run_loop(&self.run_loop_ptr);
        }
        #[cfg(target_os = "windows")]
        {
            windows_impl::post_quit_to_hook_thread(&self.hook_thread_id);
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
                        if matches!(code, 64 | 108) && !self.alt_held {
                            self.alt_held = true;
                            out.push(InputMonitorEvent::CircleModifierChanged {
                                alt_held: true,
                                timestamp_ms,
                            });
                            if let Some(ev) = self.recognizer.on_modifier_change(true, timestamp_ms)
                            {
                                out.push(ev);
                            }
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
                            if self.alt_held {
                                self.alt_held = false;
                                out.push(InputMonitorEvent::CircleModifierChanged {
                                    alt_held: false,
                                    timestamp_ms,
                                });
                            }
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

    pub(super) const MAX_XI2_LINE_BYTES: usize = 64 * 1024;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) enum BoundedLine {
        Line,
        Oversized,
        Eof,
    }

    /// Reads one `\n`-delimited line into `out` while capping allocation at
    /// `max_bytes`. Lines exceeding `max_bytes` are drained in place through the
    /// terminating `\n` (or EOF) and reported as [`BoundedLine::Oversized`].
    pub(super) fn read_bounded_xi2_line<R: BufRead>(
        reader: &mut R,
        out: &mut Vec<u8>,
        max_bytes: usize,
    ) -> std::io::Result<BoundedLine> {
        out.clear();
        let mut saw_any_bytes = false;
        let mut oversized = false;

        loop {
            let chunk = match reader.fill_buf() {
                Ok(buf) => buf,
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(err) => return Err(err),
            };
            if chunk.is_empty() {
                if !saw_any_bytes {
                    return Ok(BoundedLine::Eof);
                }
                return Ok(if oversized {
                    BoundedLine::Oversized
                } else {
                    BoundedLine::Line
                });
            }

            saw_any_bytes = true;
            let newline_pos = chunk.iter().position(|&b| b == b'\n');
            let (segment, consumed, found_newline) = match newline_pos {
                Some(pos) => (&chunk[..pos], pos + 1, true),
                None => (chunk, chunk.len(), false),
            };

            if !oversized {
                if out.len().saturating_add(segment.len()) > max_bytes {
                    oversized = true;
                    out.clear();
                } else {
                    out.extend_from_slice(segment);
                }
            }

            reader.consume(consumed);

            if found_newline {
                if oversized {
                    return Ok(BoundedLine::Oversized);
                }
                if out.last() == Some(&b'\r') {
                    out.pop();
                }
                return Ok(BoundedLine::Line);
            }
        }
    }

    pub(super) fn build_xinput_command() -> Command {
        let mut cmd = Command::new("xinput");
        vibex_core::process_environment::sanitize_inherited_appimage_environment(&mut cmd);
        cmd.args(["test-xi2", "--root"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        cmd
    }

    fn run_x11_monitor_thread(
        tx: mpsc::UnboundedSender<InputMonitorEvent>,
        synthetic: Arc<SyntheticActionTracker>,
        stop_flag: Arc<std::sync::atomic::AtomicBool>,
        child_pid: Arc<Mutex<Option<u32>>>,
    ) {
        let mut child = match build_xinput_command().spawn() {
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
            let _ = child.wait();
            *child_pid.lock().unwrap_or_else(|e| e.into_inner()) = None;
            return;
        };

        let mut parser = Xi2BlockParser::default();
        let mut reader = BufReader::new(stdout);
        let mut line_buf = Vec::new();
        while !stop_flag.load(Ordering::Acquire) {
            match read_bounded_xi2_line(&mut reader, &mut line_buf, MAX_XI2_LINE_BYTES) {
                Ok(BoundedLine::Eof) | Err(_) => break,
                Ok(BoundedLine::Oversized) => continue,
                Ok(BoundedLine::Line) => {
                    if stop_flag.load(Ordering::Acquire) {
                        break;
                    }
                    let line = String::from_utf8_lossy(&line_buf);
                    let now_ms = unix_timestamp_ms();
                    for ev in parser.feed_line(&line, now_ms, &synthetic) {
                        if tx.send(ev).is_err() {
                            stop_flag.store(true, Ordering::Release);
                            break;
                        }
                    }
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
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    use tokio::sync::mpsc;
    use vibex_core::unix_timestamp_ms;

    use super::{
        InputMonitorEvent, MacosEventDispatcher, MacosRawEvent, SyntheticActionTracker,
        SystemInputMonitor,
    };

    const K_CG_HID_EVENT_TAP: u32 = 0;
    const K_CG_HEAD_INSERT_EVENT_TAP: u32 = 0;
    const K_CG_EVENT_TAP_OPTION_LISTEN_ONLY: u32 = 1;
    const K_CG_KEYBOARD_EVENT_KEYCODE: u32 = 9;
    const K_CG_EVENT_SOURCE_STATE_ID: u32 = 45;
    const K_CG_EVENT_TAP_DISABLED_BY_TIMEOUT: u32 = 0xFFFF_FFFE;
    const K_CG_EVENT_TAP_DISABLED_BY_USER_INPUT: u32 = 0xFFFF_FFFF;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGPoint {
        x: f64,
        y: f64,
    }

    type CGEventTapCallBack = unsafe extern "C" fn(
        proxy: *mut c_void,
        event_type: u32,
        event: *mut c_void,
        user_info: *mut c_void,
    ) -> *mut c_void;

    #[link(name = "ApplicationServices", kind = "framework")]
    unsafe extern "C" {
        fn CGPreflightListenEventAccess() -> bool;
        fn CGEventTapCreate(
            tap: u32,
            place: u32,
            options: u32,
            events_of_interest: u64,
            callback: CGEventTapCallBack,
            user_info: *mut c_void,
        ) -> *mut c_void;
        fn CGEventTapEnable(tap: *mut c_void, enable: bool);
        fn CGEventGetLocation(event: *mut c_void) -> CGPoint;
        fn CGEventGetFlags(event: *mut c_void) -> u64;
        fn CGEventGetIntegerValueField(event: *mut c_void, field: u32) -> i64;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFRunLoopCommonModes: *const c_void;
        fn CFMachPortCreateRunLoopSource(
            allocator: *const c_void,
            port: *mut c_void,
            order: isize,
        ) -> *mut c_void;
        fn CFRunLoopGetCurrent() -> *mut c_void;
        fn CFRunLoopAddSource(rl: *mut c_void, source: *mut c_void, mode: *const c_void);
        fn CFRunLoopRun();
        fn CFRunLoopStop(rl: *mut c_void);
        fn CFRelease(cf: *const c_void);
    }

    struct TapCallbackCtx {
        tx: mpsc::UnboundedSender<InputMonitorEvent>,
        synthetic: Arc<SyntheticActionTracker>,
        stop_flag: Arc<AtomicBool>,
        dispatcher: MacosEventDispatcher,
        tap_port: *mut c_void,
        run_loop: *mut c_void,
    }

    unsafe extern "C" fn event_tap_callback(
        _proxy: *mut c_void,
        event_type: u32,
        event: *mut c_void,
        user_info: *mut c_void,
    ) -> *mut c_void {
        if user_info.is_null() {
            return event;
        }
        // SAFETY: `user_info` points to `Box<TapCallbackCtx>` owned by the tap
        // thread for the full lifetime of `CFRunLoopRun()`.
        let ctx = unsafe { &mut *(user_info as *mut TapCallbackCtx) };

        if ctx.stop_flag.load(Ordering::Acquire) {
            if !ctx.run_loop.is_null() {
                unsafe { CFRunLoopStop(ctx.run_loop) };
            }
            return event;
        }

        if matches!(
            event_type,
            K_CG_EVENT_TAP_DISABLED_BY_TIMEOUT | K_CG_EVENT_TAP_DISABLED_BY_USER_INPUT
        ) {
            if !ctx.tap_port.is_null() {
                unsafe { CGEventTapEnable(ctx.tap_port, true) };
            }
            return event;
        }

        if event.is_null() {
            return event;
        }

        let loc = unsafe { CGEventGetLocation(event) };
        let flags = unsafe { CGEventGetFlags(event) };
        let keycode = unsafe { CGEventGetIntegerValueField(event, K_CG_KEYBOARD_EVENT_KEYCODE) };
        let source_state_id =
            unsafe { CGEventGetIntegerValueField(event, K_CG_EVENT_SOURCE_STATE_ID) };
        let now_ms = unix_timestamp_ms();

        let emitted = ctx.dispatcher.handle_event(
            MacosRawEvent {
                event_type,
                point: (loc.x, loc.y),
                flags,
                keycode,
                source_state_id,
                timestamp_ms: now_ms,
            },
            &ctx.synthetic,
        );
        for ev in emitted {
            if ctx.tx.send(ev).is_err() {
                ctx.stop_flag.store(true, Ordering::Release);
                if !ctx.run_loop.is_null() {
                    unsafe { CFRunLoopStop(ctx.run_loop) };
                }
                break;
            }
        }
        event
    }

    pub(super) fn stop_run_loop(run_loop_ptr: &Arc<Mutex<usize>>) {
        let ptr = {
            let mut guard = run_loop_ptr.lock().unwrap_or_else(|e| e.into_inner());
            let prev = *guard;
            *guard = 0;
            prev
        };
        if ptr != 0 {
            // SAFETY: valid `CFRunLoopRef` stored while `CFRunLoopRun` is active.
            unsafe {
                CFRunLoopStop(ptr as *mut c_void);
            }
        }
    }

    impl SystemInputMonitor {
        pub(super) fn start_macos(
            &mut self,
            tx: mpsc::UnboundedSender<InputMonitorEvent>,
            synthetic: Arc<SyntheticActionTracker>,
        ) {
            // SAFETY: stateless CoreGraphics permission preflight check.
            let granted = unsafe { CGPreflightListenEventAccess() };
            if !granted {
                let _ = tx.send(InputMonitorEvent::MonitorDegraded {
                    reason: "macOS Input Monitoring permission is not granted; enable Vibex in System Settings > Privacy & Security > Input Monitoring.".to_string(),
                });
                return;
            }

            let stop_flag = Arc::clone(&self.stop_flag);
            let run_loop_ptr = Arc::clone(&self.run_loop_ptr);
            if let Ok(handle) = std::thread::Builder::new()
                .name("vibex-live-macos-input".to_string())
                .spawn(move || {
                    let mask: u64 = (1u64 << MacosEventDispatcher::CG_EVENT_LEFT_MOUSE_DOWN)
                        | (1u64 << MacosEventDispatcher::CG_EVENT_LEFT_MOUSE_UP)
                        | (1u64 << MacosEventDispatcher::CG_EVENT_MOUSE_MOVED)
                        | (1u64 << MacosEventDispatcher::CG_EVENT_LEFT_MOUSE_DRAGGED)
                        | (1u64 << MacosEventDispatcher::CG_EVENT_KEY_DOWN)
                        | (1u64 << MacosEventDispatcher::CG_EVENT_FLAGS_CHANGED);

                    let mut ctx = Box::new(TapCallbackCtx {
                        tx: tx.clone(),
                        synthetic,
                        stop_flag: Arc::clone(&stop_flag),
                        dispatcher: MacosEventDispatcher::new(),
                        tap_port: std::ptr::null_mut(),
                        run_loop: std::ptr::null_mut(),
                    });
                    let ctx_ptr: *mut TapCallbackCtx = &mut *ctx;

                    // SAFETY: ListenOnly CGEventTap backed by `ctx` kept alive until
                    // after `CFRunLoopRun` exits and `tap` / `source` are released.
                    let tap = unsafe {
                        CGEventTapCreate(
                            K_CG_HID_EVENT_TAP,
                            K_CG_HEAD_INSERT_EVENT_TAP,
                            K_CG_EVENT_TAP_OPTION_LISTEN_ONLY,
                            mask,
                            event_tap_callback,
                            ctx_ptr as *mut c_void,
                        )
                    };
                    if tap.is_null() {
                        let _ = tx.send(InputMonitorEvent::MonitorDegraded {
                            reason: "macOS CGEventTap could not be created; verify Input Monitoring permission for Vibex.".to_string(),
                        });
                        return;
                    }

                    let source = unsafe { CFMachPortCreateRunLoopSource(std::ptr::null(), tap, 0) };
                    if source.is_null() {
                        unsafe { CFRelease(tap) };
                        let _ = tx.send(InputMonitorEvent::MonitorDegraded {
                            reason: "macOS CFRunLoopSource could not be created for global input monitoring.".to_string(),
                        });
                        return;
                    }

                    let rl = unsafe { CFRunLoopGetCurrent() };
                    ctx.tap_port = tap;
                    ctx.run_loop = rl;
                    *run_loop_ptr.lock().unwrap_or_else(|e| e.into_inner()) = rl as usize;

                    unsafe {
                        CFRunLoopAddSource(rl, source, kCFRunLoopCommonModes);
                        CGEventTapEnable(tap, true);
                    }

                    if !stop_flag.load(Ordering::Acquire) {
                        unsafe { CFRunLoopRun() };
                    }

                    *run_loop_ptr.lock().unwrap_or_else(|e| e.into_inner()) = 0;
                    unsafe {
                        CGEventTapEnable(tap, false);
                        CFRelease(source);
                        CFRelease(tap);
                    }
                    drop(ctx);
                })
            {
                self.worker = Some(handle);
            }
        }
    }
}

#[cfg(target_os = "windows")]
mod windows_impl {
    use std::cell::RefCell;
    use std::ffi::c_void;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

    use tokio::sync::mpsc;
    use vibex_core::unix_timestamp_ms;

    use super::{
        InputMonitorEvent, SyntheticActionTracker, SystemInputMonitor, Win32EventDispatcher,
    };

    const WH_KEYBOARD_LL: i32 = 13;
    const WH_MOUSE_LL: i32 = 14;
    const WM_QUIT: u32 = 0x0012;

    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    struct MsllHookStruct {
        pt: Point,
        mouse_data: u32,
        flags: u32,
        time: u32,
        extra_info: usize,
    }

    #[repr(C)]
    struct KbdllHookStruct {
        vk_code: u32,
        scan_code: u32,
        flags: u32,
        time: u32,
        extra_info: usize,
    }

    #[repr(C)]
    struct Win32Msg {
        hwnd: *mut c_void,
        message: u32,
        w_param: usize,
        l_param: isize,
        time: u32,
        pt: Point,
    }

    type HookProc = unsafe extern "system" fn(n_code: i32, w_param: usize, l_param: isize) -> isize;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn SetWindowsHookExW(
            id_hook: i32,
            lpfn: HookProc,
            h_mod: *mut c_void,
            dw_thread_id: u32,
        ) -> *mut c_void;
        fn UnhookWindowsHookEx(hhk: *mut c_void) -> i32;
        fn CallNextHookEx(hhk: *mut c_void, n_code: i32, w_param: usize, l_param: isize) -> isize;
        fn GetMessageW(
            lp_msg: *mut Win32Msg,
            hwnd: *mut c_void,
            w_msg_filter_min: u32,
            w_msg_filter_max: u32,
        ) -> i32;
        fn PostThreadMessageW(id_thread: u32, msg: u32, w_param: usize, l_param: isize) -> i32;
        fn PostQuitMessage(exit_code: i32);
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThreadId() -> u32;
    }

    struct Win32HookCtx {
        tx: mpsc::UnboundedSender<InputMonitorEvent>,
        synthetic: Arc<SyntheticActionTracker>,
        stop_flag: Arc<AtomicBool>,
        dispatcher: Win32EventDispatcher,
    }

    thread_local! {
        static WIN32_HOOK_CTX: RefCell<Option<Win32HookCtx>> = const { RefCell::new(None) };
    }

    unsafe extern "system" fn low_level_mouse_proc(
        n_code: i32,
        w_param: usize,
        l_param: isize,
    ) -> isize {
        if n_code >= 0 && l_param != 0 {
            // SAFETY: Win32 guarantees `l_param` points to `MSLLHOOKSTRUCT` when `n_code >= 0`.
            let info = unsafe { &*(l_param as *const MsllHookStruct) };
            let now_ms = unix_timestamp_ms();
            WIN32_HOOK_CTX.with(|slot| {
                let mut guard = slot.borrow_mut();
                if let Some(ctx) = guard.as_mut() {
                    if ctx.stop_flag.load(Ordering::Acquire) {
                        unsafe { PostQuitMessage(0) };
                        return;
                    }
                    let events = ctx.dispatcher.handle_mouse(
                        w_param as u32,
                        (f64::from(info.pt.x), f64::from(info.pt.y)),
                        info.flags,
                        now_ms,
                        &ctx.synthetic,
                    );
                    for ev in events {
                        if ctx.tx.send(ev).is_err() {
                            ctx.stop_flag.store(true, Ordering::Release);
                            unsafe { PostQuitMessage(0) };
                            break;
                        }
                    }
                }
            });
        }
        unsafe { CallNextHookEx(std::ptr::null_mut(), n_code, w_param, l_param) }
    }

    unsafe extern "system" fn low_level_keyboard_proc(
        n_code: i32,
        w_param: usize,
        l_param: isize,
    ) -> isize {
        if n_code >= 0 && l_param != 0 {
            // SAFETY: Win32 guarantees `l_param` points to `KBDLLHOOKSTRUCT` when `n_code >= 0`.
            let info = unsafe { &*(l_param as *const KbdllHookStruct) };
            let now_ms = unix_timestamp_ms();
            WIN32_HOOK_CTX.with(|slot| {
                let mut guard = slot.borrow_mut();
                if let Some(ctx) = guard.as_mut() {
                    if ctx.stop_flag.load(Ordering::Acquire) {
                        unsafe { PostQuitMessage(0) };
                        return;
                    }
                    let events = ctx.dispatcher.handle_keyboard(
                        w_param as u32,
                        info.vk_code,
                        info.flags,
                        now_ms,
                        &ctx.synthetic,
                    );
                    for ev in events {
                        if ctx.tx.send(ev).is_err() {
                            ctx.stop_flag.store(true, Ordering::Release);
                            unsafe { PostQuitMessage(0) };
                            break;
                        }
                    }
                }
            });
        }
        unsafe { CallNextHookEx(std::ptr::null_mut(), n_code, w_param, l_param) }
    }

    pub(super) fn post_quit_to_hook_thread(thread_id: &Arc<AtomicU32>) {
        let tid = thread_id.swap(0, Ordering::AcqRel);
        if tid != 0 {
            // SAFETY: posting `WM_QUIT` to our own hook thread's message queue.
            unsafe {
                let _ = PostThreadMessageW(tid, WM_QUIT, 0, 0);
            }
        }
    }

    impl SystemInputMonitor {
        pub(super) fn start_windows(
            &mut self,
            tx: mpsc::UnboundedSender<InputMonitorEvent>,
            synthetic: Arc<SyntheticActionTracker>,
        ) {
            let stop_flag = Arc::clone(&self.stop_flag);
            let hook_thread_id = Arc::clone(&self.hook_thread_id);
            if let Ok(handle) = std::thread::Builder::new()
                .name("vibex-live-win32-input".to_string())
                .spawn(move || {
                    let tid = unsafe { GetCurrentThreadId() };
                    hook_thread_id.store(tid, Ordering::Release);

                    WIN32_HOOK_CTX.with(|slot| {
                        *slot.borrow_mut() = Some(Win32HookCtx {
                            tx: tx.clone(),
                            synthetic,
                            stop_flag: Arc::clone(&stop_flag),
                            dispatcher: Win32EventDispatcher::new(),
                        });
                    });

                    // SAFETY: WH_MOUSE_LL / WH_KEYBOARD_LL are global low-level hooks
                    // serviced by this thread's GetMessageW pump.
                    let mouse_hook = unsafe {
                        SetWindowsHookExW(
                            WH_MOUSE_LL,
                            low_level_mouse_proc,
                            std::ptr::null_mut(),
                            0,
                        )
                    };
                    let key_hook = unsafe {
                        SetWindowsHookExW(
                            WH_KEYBOARD_LL,
                            low_level_keyboard_proc,
                            std::ptr::null_mut(),
                            0,
                        )
                    };

                    if mouse_hook.is_null() || key_hook.is_null() {
                        if !mouse_hook.is_null() {
                            unsafe { UnhookWindowsHookEx(mouse_hook) };
                        }
                        if !key_hook.is_null() {
                            unsafe { UnhookWindowsHookEx(key_hook) };
                        }
                        WIN32_HOOK_CTX.with(|slot| {
                            *slot.borrow_mut() = None;
                        });
                        hook_thread_id.store(0, Ordering::Release);
                        let _ = tx.send(InputMonitorEvent::MonitorDegraded {
                            reason: "Windows low-level input hooks could not be installed; physical yield will fall back to Companion Pill controls.".to_string(),
                        });
                        return;
                    }

                    let mut msg = Win32Msg {
                        hwnd: std::ptr::null_mut(),
                        message: 0,
                        w_param: 0,
                        l_param: 0,
                        time: 0,
                        pt: Point { x: 0, y: 0 },
                    };
                    while !stop_flag.load(Ordering::Acquire) {
                        let status = unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) };
                        if status <= 0 {
                            break;
                        }
                    }

                    unsafe {
                        let _ = UnhookWindowsHookEx(mouse_hook);
                        let _ = UnhookWindowsHookEx(key_hook);
                    }
                    WIN32_HOOK_CTX.with(|slot| {
                        *slot.borrow_mut() = None;
                    });
                    hook_thread_id.store(0, Ordering::Release);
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

    #[cfg(target_os = "linux")]
    #[test]
    fn bounded_xi2_line_reader_drains_oversized_lines_without_breaking_next_block() {
        use std::io::{BufReader, Cursor};

        let max_bytes = 64usize;
        let oversized_payload = "X".repeat(max_bytes * 5);
        let exact_limit_line = "Y".repeat(max_bytes);
        let stream = format!(
            "EVENT type 13 (RawKeyPress)\r\n\
             {oversized_payload}\n\
             {exact_limit_line}\n\
             EVENT type 13 (RawKeyPress)\n\
                 detail: 9\n\
             EVENT type 17 (RawMotion)\n\
                 root: 150.00/240.00"
        );

        // Use a tiny BufReader capacity (11 bytes) so lines span multiple fill_buf calls.
        let mut reader = BufReader::with_capacity(11, Cursor::new(stream.into_bytes()));
        let mut buf = Vec::new();
        let mut parser = linux_impl::Xi2BlockParser::default();
        let tracker = SyntheticActionTracker::new();
        let mut emitted = Vec::new();
        let mut saw_oversized = false;
        let mut saw_exact_limit = false;

        loop {
            match linux_impl::read_bounded_xi2_line(&mut reader, &mut buf, max_bytes).unwrap() {
                linux_impl::BoundedLine::Eof => break,
                linux_impl::BoundedLine::Oversized => {
                    saw_oversized = true;
                    assert!(
                        buf.is_empty(),
                        "oversized line must clear buffer instead of keeping unbounded bytes"
                    );
                }
                linux_impl::BoundedLine::Line => {
                    assert!(
                        buf.len() <= max_bytes,
                        "line buffer len {} exceeded max_bytes {max_bytes}",
                        buf.len()
                    );
                    let line = String::from_utf8_lossy(&buf);
                    if line == exact_limit_line {
                        saw_exact_limit = true;
                    }
                    emitted.extend(parser.feed_line(&line, 100, &tracker));
                }
            }
        }

        assert!(saw_oversized, "oversized line must be detected and drained");
        assert!(saw_exact_limit, "line at exact limit must be preserved");
        assert!(
            buf.capacity() <= max_bytes * 2,
            "line buffer capacity {} must stay tightly bounded",
            buf.capacity()
        );
        assert!(
            emitted.iter().any(|ev| matches!(
                ev,
                InputMonitorEvent::HostSignal(HostInputSignal::KeyPress {
                    is_escape: true,
                    is_synthetic: false,
                    ..
                })
            )),
            "subsequent XI2 RawKeyPress block after oversized line must parse cleanly: {emitted:?}"
        );
        assert!(
            emitted.iter().any(|ev| matches!(
                ev,
                InputMonitorEvent::HostSignal(HostInputSignal::PointerMove {
                    point: (x, y),
                    is_synthetic: false,
                    ..
                }) if (*x - 150.0).abs() < f64::EPSILON && (*y - 240.0).abs() < f64::EPSILON
            )),
            "final XI2 RawMotion block without trailing newline must parse cleanly: {emitted:?}"
        );

        // Oversized line terminated by EOF without newline must drain cleanly and then hit EOF.
        let mut eof_reader = BufReader::with_capacity(
            7,
            Cursor::new(vec![b'Z'; linux_impl::MAX_XI2_LINE_BYTES + 128]),
        );
        let mut eof_buf = Vec::new();
        assert_eq!(
            linux_impl::read_bounded_xi2_line(
                &mut eof_reader,
                &mut eof_buf,
                linux_impl::MAX_XI2_LINE_BYTES
            )
            .unwrap(),
            linux_impl::BoundedLine::Oversized
        );
        assert!(eof_buf.is_empty());
        assert_eq!(
            linux_impl::read_bounded_xi2_line(
                &mut eof_reader,
                &mut eof_buf,
                linux_impl::MAX_XI2_LINE_BYTES
            )
            .unwrap(),
            linux_impl::BoundedLine::Eof
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "invoked as a child process by xinput AppImage sanitization test"]
    fn xinput_command_appimage_sanitization_helper() {
        use std::collections::BTreeMap;
        use std::ffi::{OsStr, OsString};

        if std::env::var_os("VIBEX_TEST_XINPUT_APPIMAGE").is_none() {
            return;
        }
        let cmd = linux_impl::build_xinput_command();
        assert_eq!(cmd.get_program(), "xinput");
        let args: Vec<&str> = cmd.get_args().map(|arg| arg.to_str().unwrap()).collect();
        assert_eq!(args, vec!["test-xi2", "--root"]);

        let envs: BTreeMap<OsString, Option<OsString>> = cmd
            .get_envs()
            .map(|(key, value)| (key.to_os_string(), value.map(OsStr::to_os_string)))
            .collect();
        assert_eq!(
            envs.get(OsStr::new("LD_LIBRARY_PATH")),
            Some(&Some(OsString::from("/opt/host/lib")))
        );
        assert_eq!(envs.get(OsStr::new("APPDIR")), Some(&None));
        assert_eq!(envs.get(OsStr::new("APPIMAGE")), Some(&None));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn x11_monitor_sanitizes_xinput_appimage_env_and_reaps_on_missing_stdout() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "input_monitor::tests::xinput_command_appimage_sanitization_helper",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("VIBEX_TEST_XINPUT_APPIMAGE", "1")
            .env("APPDIR", "/tmp/.mount_vibex-test")
            .env("APPIMAGE", "/opt/Vibex.AppImage")
            .env(
                "LD_LIBRARY_PATH",
                "/tmp/.mount_vibex-test/usr/lib:/opt/host/lib",
            )
            .output()
            .expect("spawn xinput AppImage test helper");
        assert!(
            output.status.success(),
            "xinput AppImage helper failed: stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );

        let source = include_str!("input_monitor.rs");
        let production = source.split("\n#[cfg(test)]").next().unwrap_or(source);
        let missing_stdout_branch = production
            .split("let Some(stdout) = child.stdout.take() else {")
            .nth(1)
            .and_then(|rest| rest.split("};").next())
            .expect("missing-stdout branch in run_x11_monitor_thread");
        assert!(missing_stdout_branch.contains("child.kill()"));
        assert!(missing_stdout_branch.contains("child.wait()"));
        assert!(missing_stdout_branch.contains("= None;"));
    }

    #[test]
    fn macos_dispatcher_filters_private_source_tracks_escape_and_option_circle_drag() {
        let tracker = SyntheticActionTracker::new();
        let mut dispatcher = MacosEventDispatcher::new();
        let opt = MacosEventDispatcher::CG_EVENT_FLAG_MASK_ALTERNATE;

        // Private (synthetic) event source is marked synthetic and does not trigger circle drag.
        let syn = dispatcher.handle_event(
            MacosRawEvent {
                event_type: MacosEventDispatcher::CG_EVENT_LEFT_MOUSE_DOWN,
                point: (50.0, 60.0),
                flags: opt,
                keycode: 0,
                source_state_id: MacosEventDispatcher::CG_EVENT_SOURCE_STATE_PRIVATE,
                timestamp_ms: 100,
            },
            &tracker,
        );
        assert!(matches!(
            syn.as_slice(),
            [InputMonitorEvent::HostSignal(
                HostInputSignal::PointerClick {
                    is_synthetic: true,
                    ..
                }
            )]
        ));

        // Physical Option + drag produces progress and finished rect.
        let _ = dispatcher.handle_event(
            MacosRawEvent {
                event_type: MacosEventDispatcher::CG_EVENT_FLAGS_CHANGED,
                point: (100.0, 100.0),
                flags: opt,
                keycode: 0,
                source_state_id: 1,
                timestamp_ms: 200,
            },
            &tracker,
        );
        let _ = dispatcher.handle_event(
            MacosRawEvent {
                event_type: MacosEventDispatcher::CG_EVENT_LEFT_MOUSE_DOWN,
                point: (100.0, 100.0),
                flags: opt,
                keycode: 0,
                source_state_id: 1,
                timestamp_ms: 210,
            },
            &tracker,
        );
        let drag = dispatcher.handle_event(
            MacosRawEvent {
                event_type: MacosEventDispatcher::CG_EVENT_LEFT_MOUSE_DRAGGED,
                point: (220.0, 180.0),
                flags: opt,
                keycode: 0,
                source_state_id: 1,
                timestamp_ms: 220,
            },
            &tracker,
        );
        assert!(
            drag.iter()
                .any(|ev| matches!(ev, InputMonitorEvent::CircleDragProgress { .. }))
        );

        let up = dispatcher.handle_event(
            MacosRawEvent {
                event_type: MacosEventDispatcher::CG_EVENT_LEFT_MOUSE_UP,
                point: (220.0, 180.0),
                flags: opt,
                keycode: 0,
                source_state_id: 1,
                timestamp_ms: 230,
            },
            &tracker,
        );
        assert!(matches!(
            up.as_slice(),
            [InputMonitorEvent::CircleDragFinished { rect, .. }]
                if rect.x == 100.0 && rect.y == 100.0 && rect.width == 120.0 && rect.height == 80.0
        ));

        // Escape keycode 53 is always emitted as is_escape: true, non-synthetic.
        let esc = dispatcher.handle_event(
            MacosRawEvent {
                event_type: MacosEventDispatcher::CG_EVENT_KEY_DOWN,
                point: (0.0, 0.0),
                flags: 0,
                keycode: MacosEventDispatcher::KVK_ESCAPE,
                source_state_id: 1,
                timestamp_ms: 240,
            },
            &tracker,
        );
        assert!(matches!(
            esc.as_slice(),
            [InputMonitorEvent::HostSignal(HostInputSignal::KeyPress {
                is_escape: true,
                is_synthetic: false,
                ..
            })]
        ));
    }

    #[test]
    fn win32_dispatcher_filters_injected_flags_tracks_escape_and_alt_circle_drag() {
        let tracker = SyntheticActionTracker::new();
        let mut dispatcher = Win32EventDispatcher::new();

        // LLMHF_INJECTED mouse click is strictly marked synthetic.
        let syn_click = dispatcher.handle_mouse(
            Win32EventDispatcher::WM_LBUTTONDOWN,
            (10.0, 20.0),
            Win32EventDispatcher::LLMHF_INJECTED_MASK,
            100,
            &tracker,
        );
        assert!(matches!(
            syn_click.as_slice(),
            [InputMonitorEvent::HostSignal(
                HostInputSignal::PointerClick {
                    is_synthetic: true,
                    ..
                }
            )]
        ));

        // Hold Alt (VK_LMENU) + drag across (100, 120) -> (260, 200) -> release.
        let _ = dispatcher.handle_keyboard(
            Win32EventDispatcher::WM_SYSKEYDOWN,
            Win32EventDispatcher::VK_LMENU,
            0,
            200,
            &tracker,
        );
        let _ = dispatcher.handle_mouse(
            Win32EventDispatcher::WM_LBUTTONDOWN,
            (100.0, 120.0),
            0,
            210,
            &tracker,
        );
        let moving = dispatcher.handle_mouse(
            Win32EventDispatcher::WM_MOUSEMOVE,
            (260.0, 200.0),
            0,
            220,
            &tracker,
        );
        assert!(
            moving
                .iter()
                .any(|ev| matches!(ev, InputMonitorEvent::CircleDragProgress { .. }))
        );
        let finished = dispatcher.handle_mouse(
            Win32EventDispatcher::WM_LBUTTONUP,
            (260.0, 200.0),
            0,
            230,
            &tracker,
        );
        assert!(matches!(
            finished.as_slice(),
            [InputMonitorEvent::CircleDragFinished { rect, .. }]
                if rect.x == 100.0 && rect.y == 120.0 && rect.width == 160.0 && rect.height == 80.0
        ));

        // Physical Escape vs injected Escape.
        let esc = dispatcher.handle_keyboard(
            Win32EventDispatcher::WM_KEYDOWN,
            Win32EventDispatcher::VK_ESCAPE,
            0,
            240,
            &tracker,
        );
        assert!(matches!(
            esc.as_slice(),
            [InputMonitorEvent::HostSignal(HostInputSignal::KeyPress {
                is_escape: true,
                is_synthetic: false,
                ..
            })]
        ));
        let syn_esc = dispatcher.handle_keyboard(
            Win32EventDispatcher::WM_KEYDOWN,
            Win32EventDispatcher::VK_ESCAPE,
            Win32EventDispatcher::LLKHF_INJECTED_MASK,
            250,
            &tracker,
        );
        assert!(matches!(
            syn_esc.as_slice(),
            [InputMonitorEvent::HostSignal(HostInputSignal::KeyPress {
                is_escape: true,
                is_synthetic: true,
                ..
            })]
        ));
    }

    #[test]
    fn simulated_input_monitor_classifies_synchronously_and_stops_cleanly() {
        let tracker = Arc::new(SyntheticActionTracker::new());
        tracker.record_pointer_action(Some((100.0, 200.0)), 1_000);

        let (mut monitor, handle) = SimulatedInputMonitor::new();
        // Events queued prior to start() are flushed in FIFO order upon start().
        assert!(handle.send_circle_modifier(true, 990));

        let mut rx = monitor.start(Arc::clone(&tracker)).unwrap();
        assert!(handle.send_signal(HostInputSignal::PointerMove {
            point: (102.0, 201.0),
            timestamp_ms: 1_020,
            is_synthetic: false,
        }));
        assert!(handle.send_signal(HostInputSignal::KeyPress {
            is_escape: true,
            timestamp_ms: 1_030,
            is_synthetic: false,
        }));

        assert_eq!(
            rx.try_recv().unwrap(),
            InputMonitorEvent::CircleModifierChanged {
                alt_held: true,
                timestamp_ms: 990,
            }
        );
        assert_eq!(
            rx.try_recv().unwrap(),
            InputMonitorEvent::HostSignal(HostInputSignal::PointerMove {
                point: (102.0, 201.0),
                timestamp_ms: 1_020,
                is_synthetic: true,
            })
        );
        assert_eq!(
            rx.try_recv().unwrap(),
            InputMonitorEvent::HostSignal(HostInputSignal::KeyPress {
                is_escape: true,
                timestamp_ms: 1_030,
                is_synthetic: false,
            })
        );

        monitor.stop();
        assert!(!handle.send_circle_modifier(false, 1_040));
    }
}
