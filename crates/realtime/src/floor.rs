//! Three-state collaborative floor control (`FloorController`) and deictic
//! pointer grounding (`DeicticPointerTracker`) for Vibex Bot Live Co-Pilot.

use std::collections::VecDeque;

use vibex_core::{
    BotLiveCoPilotMode, BotLiveCoPilotPhase, BotLivePointerGesture, ComputerRect,
    DeicticPointerContext,
};

use crate::vision::{CLICK_RIPPLE_WINDOW_MS, POINTER_TRAIL_WINDOW_MS, PointerOverlayState};

/// Physical pointer displacement deadband (logical px) before yielding a foreground action.
pub const FLOOR_POINTER_DEADBAND_PX: f64 = 12.0;
/// Maximum interval between two physical `Escape` presses to trigger emergency hard stop.
pub const HARD_STOP_DOUBLE_ESC_WINDOW_MS: i64 = 1_000;
/// Pointer ring-buffer retention window (3 seconds per spec §5.1).
pub const POINTER_HISTORY_WINDOW_MS: i64 = 3_000;
/// Pointer pause duration required to recognize a `Dwell` gesture (350 ms).
pub const POINTER_DWELL_THRESHOLD_MS: i64 = 350;
/// Maximum jitter radius (logical px) while remaining in a dwell cluster.
pub const POINTER_DWELL_RADIUS_PX: f64 = 8.0;

/// Physical (or synthetic) input signal observed from the host OS.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HostInputSignal {
    PointerMove {
        point: (f64, f64),
        timestamp_ms: i64,
        /// `true` for synthetic events injected by `cua-driver`; ignored by yield logic.
        is_synthetic: bool,
    },
    PointerClick {
        point: (f64, f64),
        timestamp_ms: i64,
        is_synthetic: bool,
    },
    KeyPress {
        is_escape: bool,
        timestamp_ms: i64,
        is_synthetic: bool,
    },
}

/// Reaction emitted by [`FloorController`] when processing a host event or command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FloorReaction {
    /// No state transition needed.
    None,
    /// Bot politely yielded foreground control to human (`Acting -> Watching`);
    /// caller MUST cancel queued actions (<= 20 ms) while keeping voice + vision alive.
    YieldedToHuman { new_generation: u64 },
    /// Emergency hard stop (`Esc × 2` or spoken stop); caller MUST drop action queue,
    /// flush playback, clear overlay, and require explicit human resume.
    HardStopped { new_generation: u64 },
}

/// Authoritative three-state floor controller enforcing collaborative yielding
/// without aborting the live voice session.
#[derive(Debug)]
pub struct FloorController {
    mode: BotLiveCoPilotMode,
    phase: BotLiveCoPilotPhase,
    scene_generation: u64,
    acting_foreground: bool,
    action_origin_pointer: Option<(f64, f64)>,
    last_escape_ms: Option<i64>,
    needs_fresh_observation: bool,
    hard_stopped: bool,
}

impl FloorController {
    pub fn new(mode: BotLiveCoPilotMode) -> Self {
        let phase = match mode {
            BotLiveCoPilotMode::Guide => BotLiveCoPilotPhase::Guide,
            BotLiveCoPilotMode::CoOp => BotLiveCoPilotPhase::Listening,
            BotLiveCoPilotMode::Demonstrate => BotLiveCoPilotPhase::Watching,
        };
        Self {
            mode,
            phase,
            scene_generation: 1,
            acting_foreground: false,
            action_origin_pointer: None,
            last_escape_ms: None,
            needs_fresh_observation: false,
            hard_stopped: false,
        }
    }

    pub fn mode(&self) -> BotLiveCoPilotMode {
        self.mode
    }

    pub fn phase(&self) -> BotLiveCoPilotPhase {
        self.phase
    }

    pub fn scene_generation(&self) -> u64 {
        self.scene_generation
    }

    pub fn is_hard_stopped(&self) -> bool {
        self.hard_stopped
    }

    pub fn needs_fresh_observation(&self) -> bool {
        self.needs_fresh_observation
    }

    /// Marks that a fresh desktop observation completed after a yield or barge-in.
    pub fn mark_fresh_observation(&mut self) {
        self.needs_fresh_observation = false;
    }

    /// Changes collaborative mode (ignored if currently hard-stopped until human resumes).
    pub fn set_mode(&mut self, mode: BotLiveCoPilotMode) -> bool {
        if self.hard_stopped {
            return false;
        }
        self.mode = mode;
        self.acting_foreground = false;
        self.action_origin_pointer = None;
        self.scene_generation += 1;
        self.phase = match mode {
            BotLiveCoPilotMode::Guide => BotLiveCoPilotPhase::Guide,
            BotLiveCoPilotMode::CoOp => BotLiveCoPilotPhase::Listening,
            BotLiveCoPilotMode::Demonstrate => BotLiveCoPilotPhase::Watching,
        };
        true
    }

    /// Attempts to enter `Acting` for a desktop action batch.
    ///
    /// Returns `Ok(scene_generation)` if permitted, or `Err(reason)` if blocked by
    /// mode (`Guide` / `Demonstrate`), `Watching`, `Paused`, `AwaitingConfirm`, or `HardStopped`.
    pub fn begin_action(
        &mut self,
        foreground: bool,
        current_pointer: Option<(f64, f64)>,
    ) -> Result<u64, &'static str> {
        if self.hard_stopped || self.phase == BotLiveCoPilotPhase::Stopped {
            return Err("session is hard-stopped and requires explicit human resume");
        }
        if !self.mode.allows_desktop_input() {
            return Err("current mode does not allow desktop input");
        }
        if self.phase == BotLiveCoPilotPhase::Paused {
            return Err("session is paused");
        }
        if self.phase == BotLiveCoPilotPhase::AwaitingConfirm {
            return Err("awaiting owner confirmation");
        }
        if self.phase == BotLiveCoPilotPhase::Watching {
            return Err("bot yielded to human input; waiting for owner continuation");
        }
        if self.needs_fresh_observation {
            return Err("fresh desktop re-observation required after yield or barge-in");
        }

        self.phase = BotLiveCoPilotPhase::Acting;
        self.acting_foreground = foreground;
        self.action_origin_pointer = current_pointer;
        Ok(self.scene_generation)
    }

    /// Completes an action batch cleanly, returning to `Listening` if still in `Acting`.
    pub fn finish_action(&mut self) {
        if self.phase == BotLiveCoPilotPhase::Acting {
            self.acting_foreground = false;
            self.action_origin_pointer = None;
            self.phase = BotLiveCoPilotPhase::Listening;
        }
    }

    /// Enters `AwaitingConfirm` while a Target-Anchored Confirm Pill is pending.
    pub fn enter_confirm(&mut self) {
        if !self.hard_stopped && self.phase != BotLiveCoPilotPhase::Stopped {
            self.acting_foreground = false;
            self.phase = BotLiveCoPilotPhase::AwaitingConfirm;
        }
    }

    /// Leaves `AwaitingConfirm` after resolution.
    pub fn exit_confirm(&mut self) {
        if self.phase == BotLiveCoPilotPhase::AwaitingConfirm {
            self.phase = match self.mode {
                BotLiveCoPilotMode::Guide => BotLiveCoPilotPhase::Guide,
                BotLiveCoPilotMode::CoOp => BotLiveCoPilotPhase::Listening,
                BotLiveCoPilotMode::Demonstrate => BotLiveCoPilotPhase::Watching,
            };
        }
    }

    /// Handles a voice barge-in: bumps generation, stops current action, requires re-observation.
    pub fn on_barge_in(&mut self) -> u64 {
        self.scene_generation += 1;
        self.acting_foreground = false;
        self.action_origin_pointer = None;
        self.needs_fresh_observation = true;
        if self.phase == BotLiveCoPilotPhase::Acting {
            self.phase = BotLiveCoPilotPhase::Listening;
        }
        self.scene_generation
    }

    /// Owner resumes from `Watching` (e.g. says "继续" / new spoken instruction),
    /// forcing a fresh re-observation before the next `live_act`.
    ///
    /// Note: this does NOT clear `HardStopped`; use [`Self::human_resume_from_stop`].
    pub fn on_owner_continue(&mut self) -> bool {
        if self.hard_stopped || self.phase == BotLiveCoPilotPhase::Paused {
            return false;
        }
        if self.phase == BotLiveCoPilotPhase::Watching && self.mode == BotLiveCoPilotMode::CoOp {
            self.phase = BotLiveCoPilotPhase::Listening;
            self.needs_fresh_observation = true;
            return true;
        }
        false
    }

    pub fn pause(&mut self) {
        if !self.hard_stopped {
            self.acting_foreground = false;
            self.scene_generation += 1;
            self.phase = BotLiveCoPilotPhase::Paused;
        }
    }

    /// Explicit human-only resume from `Paused` or `HardStopped`.
    pub fn human_resume(&mut self) {
        self.hard_stopped = false;
        self.acting_foreground = false;
        self.action_origin_pointer = None;
        self.last_escape_ms = None;
        self.needs_fresh_observation = true;
        self.scene_generation += 1;
        self.phase = match self.mode {
            BotLiveCoPilotMode::Guide => BotLiveCoPilotPhase::Guide,
            BotLiveCoPilotMode::CoOp => BotLiveCoPilotPhase::Listening,
            BotLiveCoPilotMode::Demonstrate => BotLiveCoPilotPhase::Watching,
        };
    }

    /// Triggers emergency hard stop (from `Esc × 2` or spoken hard stop).
    pub fn trigger_hard_stop(&mut self) -> FloorReaction {
        self.hard_stopped = true;
        self.acting_foreground = false;
        self.action_origin_pointer = None;
        self.needs_fresh_observation = true;
        self.scene_generation += 1;
        self.phase = BotLiveCoPilotPhase::Stopped;
        FloorReaction::HardStopped {
            new_generation: self.scene_generation,
        }
    }

    /// Processes a host physical or synthetic input signal.
    pub fn on_host_input(&mut self, signal: HostInputSignal) -> FloorReaction {
        match signal {
            HostInputSignal::KeyPress {
                is_escape,
                timestamp_ms,
                is_synthetic,
            } => {
                if is_synthetic {
                    return FloorReaction::None;
                }
                if is_escape {
                    if let Some(prev) = self.last_escape_ms
                        && timestamp_ms.saturating_sub(prev) <= HARD_STOP_DOUBLE_ESC_WINDOW_MS
                    {
                        self.last_escape_ms = None;
                        return self.trigger_hard_stop();
                    }
                    self.last_escape_ms = Some(timestamp_ms);
                    // Even a single Esc while acting foreground yields immediately.
                    if self.phase == BotLiveCoPilotPhase::Acting && self.acting_foreground {
                        return self.yield_to_human();
                    }
                    return FloorReaction::None;
                }

                self.last_escape_ms = None;
                if self.phase == BotLiveCoPilotPhase::Acting && self.acting_foreground {
                    return self.yield_to_human();
                }
                FloorReaction::None
            }
            HostInputSignal::PointerMove {
                point,
                is_synthetic,
                ..
            } => {
                if is_synthetic {
                    return FloorReaction::None;
                }
                if self.phase == BotLiveCoPilotPhase::Acting && self.acting_foreground {
                    let origin = match self.action_origin_pointer {
                        Some(origin) => origin,
                        None => {
                            self.action_origin_pointer = Some(point);
                            return FloorReaction::None;
                        }
                    };
                    let dist = ((point.0 - origin.0).powi(2) + (point.1 - origin.1).powi(2)).sqrt();
                    if dist > FLOOR_POINTER_DEADBAND_PX {
                        return self.yield_to_human();
                    }
                }
                FloorReaction::None
            }
            HostInputSignal::PointerClick { is_synthetic, .. } => {
                if is_synthetic {
                    return FloorReaction::None;
                }
                if self.phase == BotLiveCoPilotPhase::Acting && self.acting_foreground {
                    return self.yield_to_human();
                }
                FloorReaction::None
            }
        }
    }

    fn yield_to_human(&mut self) -> FloorReaction {
        self.acting_foreground = false;
        self.action_origin_pointer = None;
        self.needs_fresh_observation = true;
        self.scene_generation += 1;
        self.phase = BotLiveCoPilotPhase::Watching;
        FloorReaction::YieldedToHuman {
            new_generation: self.scene_generation,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct PointerSample {
    point: (f64, f64),
    timestamp_ms: i64,
}

/// Tracks recent physical pointer history (`3 s` bounded buffer), recognizes
/// dwell / click / circle / selection gestures, and produces outbound overlay
/// markers and sanitized [`DeicticPointerContext`] snapshots.
#[derive(Debug, Default)]
pub struct DeicticPointerTracker {
    samples: VecDeque<PointerSample>,
    dwell_anchor: Option<PointerSample>,
    dwell_reported_at_ms: Option<i64>,
    recent_click: Option<PointerSample>,
    active_circle: Option<(ComputerRect, i64)>,
    latest_context: Option<DeicticPointerContext>,
}

impl DeicticPointerTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn latest_cursor(&self) -> Option<(f64, f64)> {
        self.samples.back().map(|s| s.point)
    }

    pub fn latest_context(&self) -> Option<&DeicticPointerContext> {
        self.latest_context.as_ref()
    }

    /// Records a physical pointer move. Returns `Some((x, y))` the first time the
    /// cursor dwells stably for `>= 350 ms` so the runtime can run `ax_hit_test`.
    pub fn record_move(&mut self, point: (f64, f64), timestamp_ms: i64) -> Option<(f64, f64)> {
        self.samples.push_back(PointerSample {
            point,
            timestamp_ms,
        });
        self.prune(timestamp_ms);

        match self.dwell_anchor {
            Some(anchor) => {
                let dist = ((point.0 - anchor.point.0).powi(2)
                    + (point.1 - anchor.point.1).powi(2))
                .sqrt();
                if dist > POINTER_DWELL_RADIUS_PX {
                    self.dwell_anchor = Some(PointerSample {
                        point,
                        timestamp_ms,
                    });
                    self.dwell_reported_at_ms = None;
                    None
                } else if self.dwell_reported_at_ms.is_none()
                    && timestamp_ms.saturating_sub(anchor.timestamp_ms)
                        >= POINTER_DWELL_THRESHOLD_MS
                {
                    self.dwell_reported_at_ms = Some(timestamp_ms);
                    Some(point)
                } else {
                    None
                }
            }
            None => {
                self.dwell_anchor = Some(PointerSample {
                    point,
                    timestamp_ms,
                });
                self.dwell_reported_at_ms = None;
                None
            }
        }
    }

    /// Records a physical pointer click.
    pub fn record_click(&mut self, point: (f64, f64), timestamp_ms: i64) {
        self.samples.push_back(PointerSample {
            point,
            timestamp_ms,
        });
        self.recent_click = Some(PointerSample {
            point,
            timestamp_ms,
        });
        self.dwell_anchor = Some(PointerSample {
            point,
            timestamp_ms,
        });
        self.dwell_reported_at_ms = Some(timestamp_ms);
        self.prune(timestamp_ms);
    }

    /// Records an `Alt/Option` circled desktop region.
    pub fn record_circle(&mut self, rect: ComputerRect, timestamp_ms: i64) {
        self.active_circle = Some((rect, timestamp_ms));
        let center = (rect.x + rect.width * 0.5, rect.y + rect.height * 0.5);
        self.samples.push_back(PointerSample {
            point: center,
            timestamp_ms,
        });
        self.prune(timestamp_ms);
    }

    /// Stores a grounded (and sanitized) [`DeicticPointerContext`].
    pub fn set_grounded_context(
        &mut self,
        mut context: DeicticPointerContext,
    ) -> DeicticPointerContext {
        context.sanitize();
        if context.gesture == BotLivePointerGesture::CircleRegion
            && let Some(bounds) = context.bounds
        {
            self.active_circle = Some((bounds, context.captured_at_ms));
        }
        self.latest_context = Some(context.clone());
        context
    }

    /// Projects current pointer state into a [`PointerOverlayState`] for outbound JPEG compositing.
    pub fn overlay_state(&self, now_ms: i64) -> PointerOverlayState {
        let trail = self
            .samples
            .iter()
            .filter(|s| now_ms.saturating_sub(s.timestamp_ms) <= POINTER_TRAIL_WINDOW_MS)
            .map(|s| (s.point.0, s.point.1, s.timestamp_ms))
            .collect();
        let dwell_point = self
            .dwell_reported_at_ms
            .and_then(|_| self.dwell_anchor.map(|a| a.point));
        let recent_click = self.recent_click.and_then(|click| {
            if now_ms.saturating_sub(click.timestamp_ms) <= CLICK_RIPPLE_WINDOW_MS {
                Some((click.point.0, click.point.1, click.timestamp_ms))
            } else {
                None
            }
        });
        let circle_box = self.active_circle.and_then(|(rect, ts)| {
            if now_ms.saturating_sub(ts) <= POINTER_HISTORY_WINDOW_MS {
                Some(rect)
            } else {
                None
            }
        });
        PointerOverlayState {
            cursor: self.latest_cursor(),
            trail,
            dwell_point,
            recent_click,
            circle_box,
        }
    }

    /// Whether the user has moved or clicked within `window_ms` (drives active 1–2 FPS cadence).
    pub fn is_recently_active(&self, now_ms: i64, window_ms: i64) -> bool {
        self.samples
            .back()
            .is_some_and(|s| now_ms.saturating_sub(s.timestamp_ms) <= window_ms)
    }

    fn prune(&mut self, now_ms: i64) {
        while let Some(front) = self.samples.front() {
            if now_ms.saturating_sub(front.timestamp_ms) > POINTER_HISTORY_WINDOW_MS {
                self.samples.pop_front();
            } else {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floor_controller_yields_on_foreground_physical_move_respects_deadband_and_ignores_synthetic()
    {
        let mut floor = FloorController::new(BotLiveCoPilotMode::CoOp);
        assert_eq!(floor.phase(), BotLiveCoPilotPhase::Listening);

        // Background AX actions do NOT yield on physical pointer movement.
        let gen1 = floor.begin_action(false, Some((100.0, 100.0))).unwrap();
        assert_eq!(
            floor.on_host_input(HostInputSignal::PointerMove {
                point: (300.0, 300.0),
                timestamp_ms: 100,
                is_synthetic: false,
            }),
            FloorReaction::None
        );
        assert_eq!(floor.phase(), BotLiveCoPilotPhase::Acting);
        floor.finish_action();

        // Foreground action ignores synthetic cua-driver moves and moves <= 12 px deadband.
        floor.begin_action(true, Some((100.0, 100.0))).unwrap();
        assert_eq!(
            floor.on_host_input(HostInputSignal::PointerMove {
                point: (400.0, 400.0),
                timestamp_ms: 200,
                is_synthetic: true,
            }),
            FloorReaction::None
        );
        assert_eq!(
            floor.on_host_input(HostInputSignal::PointerMove {
                point: (108.0, 105.0),
                timestamp_ms: 210,
                is_synthetic: false,
            }),
            FloorReaction::None
        );

        // Physical move > 12 px yields cleanly to Watching without stopping voice!
        let reaction = floor.on_host_input(HostInputSignal::PointerMove {
            point: (130.0, 100.0),
            timestamp_ms: 220,
            is_synthetic: false,
        });
        assert!(matches!(
            reaction,
            FloorReaction::YieldedToHuman { new_generation } if new_generation > gen1
        ));
        assert_eq!(floor.phase(), BotLiveCoPilotPhase::Watching);
        assert!(floor.needs_fresh_observation());

        // Bot cannot act while yielded, nor after owner continue until fresh re-observation.
        assert!(floor.begin_action(false, None).is_err());
        assert!(floor.on_owner_continue());
        assert_eq!(floor.phase(), BotLiveCoPilotPhase::Listening);
        assert!(floor.begin_action(false, None).is_err());
        floor.mark_fresh_observation();
        assert!(floor.begin_action(false, None).is_ok());
    }

    #[test]
    fn double_escape_triggers_hard_stop_and_bot_cannot_self_resume() {
        let mut floor = FloorController::new(BotLiveCoPilotMode::CoOp);
        assert_eq!(
            floor.on_host_input(HostInputSignal::KeyPress {
                is_escape: true,
                timestamp_ms: 1_000,
                is_synthetic: false,
            }),
            FloorReaction::None
        );
        let stopped = floor.on_host_input(HostInputSignal::KeyPress {
            is_escape: true,
            timestamp_ms: 1_400,
            is_synthetic: false,
        });
        assert!(matches!(stopped, FloorReaction::HardStopped { .. }));
        assert!(floor.is_hard_stopped());
        assert_eq!(floor.phase(), BotLiveCoPilotPhase::Stopped);
        assert!(!floor.on_owner_continue());
        assert!(!floor.set_mode(BotLiveCoPilotMode::Guide));
        assert!(floor.begin_action(false, None).is_err());

        // Only explicit human resume unlocks the controller (and requires fresh observation).
        floor.human_resume();
        assert!(!floor.is_hard_stopped());
        assert_eq!(floor.phase(), BotLiveCoPilotPhase::Listening);
        assert!(floor.needs_fresh_observation());
    }

    #[test]
    fn pointer_tracker_detects_dwell_and_prunes_stale_samples() {
        let mut tracker = DeicticPointerTracker::new();
        assert!(tracker.record_move((100.0, 200.0), 1_000).is_none());
        assert!(tracker.record_move((103.0, 202.0), 1_250).is_none());
        // >= 350 ms within 8 px radius fires dwell once!
        assert_eq!(
            tracker.record_move((102.0, 201.0), 1_360),
            Some((102.0, 201.0))
        );
        assert!(tracker.record_move((102.0, 201.0), 1_500).is_none());

        let overlay = tracker.overlay_state(1_500);
        assert_eq!(overlay.cursor, Some((102.0, 201.0)));
        assert_eq!(overlay.dwell_point, Some((100.0, 200.0)));
        assert_eq!(overlay.trail.len(), 4);
    }
}
