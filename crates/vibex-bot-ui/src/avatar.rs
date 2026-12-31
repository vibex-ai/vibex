//! Procedural volumetric Bot avatars rendered via Native Shell (`nsh`) Canvas
//! for live animated focal views and standalone SVG for compact badges & groups.

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use futures_channel::mpsc;
use futures_util::StreamExt as _;
use nsh_core::{
    canvas::{CanvasGradient, FillRule, LineCap, LineJoin},
    element::{ClaimRequest, PointerEvents, ResponderEvent, TouchClaim},
    prelude::*,
};
use vibex_core::{
    BotAvatar, BotAvatarColor, BotAvatarKind, BotExpressionState, BotId, BotRoomRecord,
    BotStatusSnapshot, DiscoverablePeerBotSummary,
};
use vibex_ui::bot_avatar::{
    AvatarFrame, AvatarMood, AvatarMotionState, AvatarPose, AvatarRenderPalette, AvatarRgba,
    BotIdlePersonality, CHEER_REACTION_COUNT, DEFAULT_AVATAR_DEPTH, GazeTarget, ProjectedEye,
    ProjectedRibbon, SliceFillRule, blend_poses, compute_pose_with_personality,
    compute_static_pose, gallery_presets, get_or_build_volume, hash_seed, project_frame,
    render_bot_avatar_svg, resolve_bot_silhouette,
};

use crate::theme::{bot_palette, with_alpha};

static NEXT_AVATAR_CLOCK_ID: AtomicU64 = AtomicU64::new(1);

/// Consecutive active ticks without any `time_secs()` consumer or reaction
/// window before the ticker parks at 0 Hz (~132ms grace window at 30fps so
/// slow 10–15fps frames never drop demand).
const AVATAR_CLOCK_IDLE_PARK_TICKS: u8 = 4;

/// Lock-free demand & 0 Hz parking coordinator shared between `AvatarLiveClock`
/// (`Stored<Arc<AvatarClockDemand>>`) and its background ticker task.
struct AvatarClockDemand {
    demanded: AtomicBool,
    parked: AtomicBool,
    wake_tx: mpsc::UnboundedSender<()>,
}

impl AvatarClockDemand {
    fn new() -> (Arc<Self>, mpsc::UnboundedReceiver<()>) {
        let (wake_tx, wake_rx) = mpsc::unbounded();
        (
            Arc::new(Self {
                demanded: AtomicBool::new(false),
                parked: AtomicBool::new(false),
                wake_tx,
            }),
            wake_rx,
        )
    }

    /// Marks the clock as actively needed and wakes a parked ticker immediately.
    fn request_tick(&self) {
        // SeqCst pairs with `record_tick_and_try_park`'s `parked.store(true, SeqCst)` +
        // `demanded.load(SeqCst)` so a concurrent consumer can never miss a wake.
        self.demanded.store(true, Ordering::SeqCst);
        if self.parked.load(Ordering::SeqCst) {
            let _ = self.wake_tx.unbounded_send(());
        }
    }

    /// Evaluates demand for the current tick and returns `true` when the ticker
    /// should park at 0 Hz (with `parked == true` and no concurrent demand).
    fn record_tick_and_try_park(&self, reaction_active: bool, idle_ticks: &mut u8) -> bool {
        if self.demanded.swap(false, Ordering::AcqRel) || reaction_active {
            *idle_ticks = 0;
            return false;
        }
        *idle_ticks = idle_ticks.saturating_add(1);
        if *idle_ticks < AVATAR_CLOCK_IDLE_PARK_TICKS {
            return false;
        }
        self.parked.store(true, Ordering::SeqCst);
        if self.demanded.load(Ordering::SeqCst) {
            self.parked.store(false, Ordering::Release);
            *idle_ticks = 0;
            return false;
        }
        true
    }

    fn exit_park(&self) {
        self.parked.store(false, Ordering::Release);
    }
}

/// Shared lightweight 30fps animation clock owned by an NSH root so focal
/// volumetric avatars animate smoothly without resetting across snapshot pushes.
///
/// Automatically parks at 0 Hz when no reactive consumer reads [`Self::time_secs`]
/// and no happy/cheering reaction window is active, waking immediately on demand.
#[derive(Clone, Copy)]
pub struct AvatarLiveClock {
    clock_id: u64,
    time_secs: Signal<f32>,
    happy_until: Signal<f32>,
    cheering_started_at: Signal<f32>,
    cheering_until: Signal<f32>,
    cheering_seed: Signal<u32>,
    orbit_bump: Signal<u64>,
    demand: Stored<Arc<AvatarClockDemand>>,
}

impl AvatarLiveClock {
    /// Current animation clock timestamp in seconds (subscribes caller to 30fps ticks).
    pub fn time_secs(&self) -> f32 {
        self.demand.with(|d| d.request_tick());
        self.time_secs.get()
    }

    /// Reads current animation timestamp without subscribing the caller.
    pub fn peek_time_secs(&self) -> f32 {
        self.time_secs.with_untracked(|v| *v)
    }

    /// Forces subscribed live avatar canvases to repaint immediately (e.g. during
    /// interactive 3D drag even between timer ticks or under reduced motion).
    pub fn trigger_repaint(&self) {
        self.demand.with(|d| d.request_tick());
        let next = self.orbit_bump.with_untracked(|v| v.wrapping_add(1));
        self.orbit_bump.set(next);
    }

    /// Subscribes caller to immediate interactive repaint notifications.
    pub fn observe_repaint(&self) {
        let _ = self.orbit_bump.get();
    }

    /// Triggers a short joyful jump & arched-eye reaction on click/tap.
    pub fn trigger_happy(&self) {
        let now = self.peek_time_secs();
        self.happy_until.set(now + 1.15);
        self.demand.with(|d| d.request_tick());
    }

    /// Triggers a randomized, non-repeating celebratory reaction (e.g. on Bot pick or pet).
    pub fn trigger_cheering(&self) {
        let now = self.peek_time_secs();
        let prev = self.cheering_seed.with_untracked(|v| *v);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        let mut mixed = prev.wrapping_mul(0x9E37_79B9) ^ now.to_bits() ^ nanos;
        mixed ^= mixed >> 16;
        mixed = mixed.wrapping_mul(0x7FEB_352D);
        mixed ^= mixed >> 15;
        let prev_var = prev % CHEER_REACTION_COUNT;
        let mut next_var = mixed % CHEER_REACTION_COUNT;
        if next_var == prev_var {
            next_var =
                (next_var + 1 + ((mixed >> 4) % (CHEER_REACTION_COUNT - 1))) % CHEER_REACTION_COUNT;
        }
        let dir_bit = (mixed >> 3) & 1;
        self.cheering_seed
            .set(dir_bit * CHEER_REACTION_COUNT + next_var);
        self.cheering_started_at.set(now);
        self.cheering_until.set(now + 1.85);
        self.demand.with(|d| d.request_tick());
    }
}

/// Spawns a single background 30fps animation ticker scoped to the calling NSH
/// component (automatically cancelled on unmount, pauses under reduced motion
/// or when the host marks Bot animations paused, and parks at 0 Hz when no
/// live animated consumer is reading `time_secs`).
pub fn use_avatar_clock() -> AvatarLiveClock {
    let time_secs = signal(0.0_f32);
    let happy_until = signal(0.0_f32);
    let cheering_started_at = signal(0.0_f32);
    let cheering_until = signal(0.0_f32);
    let cheering_seed = signal(0_u32);
    let orbit_bump = signal(0_u64);
    let (demand_arc, mut wake_rx) = AvatarClockDemand::new();
    let demand_weak = Arc::downgrade(&demand_arc);
    let demand = stored(demand_arc);
    let bridge =
        engine_context::<std::sync::Arc<crate::bridge::BotSpaceBridge>>().map(|ctx| (*ctx).clone());
    let mut pause_rx = bridge
        .as_ref()
        .map(|bridge| bridge.subscribe_animation_pause());

    spawn(async move {
        let mut elapsed = 0.0_f32;
        let mut idle_ticks: u8 = 0;
        loop {
            let bridge_paused = bridge
                .as_ref()
                .is_some_and(|bridge| bridge.animations_paused() || bridge.reduced_motion());
            if bridge_paused {
                idle_ticks = 0;
                if let Some(rx) = pause_rx.as_mut() {
                    if rx.next().await.is_none() {
                        break;
                    }
                    while rx.try_recv().is_ok() {}
                } else {
                    timer(Duration::from_millis(500)).await;
                }
                continue;
            }
            if reduce_motion() {
                idle_ticks = 0;
                timer(Duration::from_millis(500)).await;
                continue;
            }
            if let Some(rx) = pause_rx.as_mut() {
                while rx.try_recv().is_ok() {}
            }
            timer(Duration::from_millis(33)).await;
            let still_paused = reduce_motion()
                || bridge
                    .as_ref()
                    .is_some_and(|bridge| bridge.animations_paused() || bridge.reduced_motion());
            if still_paused {
                continue;
            }
            let Some(demand) = demand_weak.upgrade() else {
                break;
            };
            let reaction_active = elapsed < happy_until.with_untracked(|v| *v)
                || elapsed < cheering_until.with_untracked(|v| *v);
            while wake_rx.try_recv().is_ok() {}
            if demand.record_tick_and_try_park(reaction_active, &mut idle_ticks) {
                // Drop the strong Arc before parking so unmounting the component
                // drops the last `wake_tx` in `Stored<Arc<AvatarClockDemand>>`
                // and terminates `wake_rx` cleanly.
                drop(demand);
                if wake_rx.next().await.is_none() {
                    break;
                }
                let Some(demand) = demand_weak.upgrade() else {
                    break;
                };
                demand.exit_park();
                while wake_rx.try_recv().is_ok() {}
                idle_ticks = 0;
                continue;
            }
            drop(demand);
            elapsed += 0.033;
            time_secs.set(elapsed);
        }
    });

    AvatarLiveClock {
        clock_id: NEXT_AVATAR_CLOCK_ID.fetch_add(1, Ordering::Relaxed),
        time_secs,
        happy_until,
        cheering_started_at,
        cheering_until,
        cheering_seed,
        orbit_bump,
        demand,
    }
}

/// Minimum pointer travel (points) before a press upgrades into a 3D orbit drag.
pub const AVATAR_DRAG_SLOP_PX: f32 = 4.5;

/// Interactive 3D press-and-drag perspective controller with spring-back inertia.
///
/// Tracks user pointer drags on a volumetric Bot avatar, converting horizontal
/// drag into 3D `yaw` (unbounded 360° spin) and vertical drag into clamped `pitch`,
/// then springing smoothly back to resting perspective on release.
#[derive(Debug, Clone, Copy)]
pub struct AvatarOrbitDrag {
    pub dragging: bool,
    pub yaw: f32,
    pub pitch: f32,
    start_yaw: f32,
    start_pitch: f32,
    grab_dx: f32,
    grab_dy: f32,
    vel_yaw: f32,
    vel_pitch: f32,
    last_step_time: f32,
    last_drag_end: f32,
}

impl Default for AvatarOrbitDrag {
    fn default() -> Self {
        Self {
            dragging: false,
            yaw: 0.0,
            pitch: 0.0,
            start_yaw: 0.0,
            start_pitch: 0.0,
            grab_dx: 0.0,
            grab_dy: 0.0,
            vel_yaw: 0.0,
            vel_pitch: 0.0,
            last_step_time: -1.0,
            last_drag_end: -10.0,
        }
    }
}

impl AvatarOrbitDrag {
    const YAW_PER_PX: f32 = 0.0155;
    const PITCH_PER_PX: f32 = 0.0145;
    const MAX_PITCH: f32 = 1.48;

    /// Returns `true` if the user is actively dragging or the spring is still settling.
    #[inline]
    pub fn is_active(&self) -> bool {
        self.dragging
            || self.yaw.abs() > 0.0015
            || self.pitch.abs() > 0.0015
            || self.vel_yaw.abs() > 0.005
            || self.vel_pitch.abs() > 0.005
    }

    /// Returns `true` if a drag ended very recently (guards against spurious clicks on release).
    #[inline]
    pub fn recently_dragged(&self, now_secs: f32) -> bool {
        self.dragging || (now_secs - self.last_drag_end) < 0.22
    }

    /// Begins a 3D orbit drag from the current residual spring angles.
    pub fn begin_drag(&mut self, initial_dx: f32, initial_dy: f32, now_secs: f32) {
        self.dragging = true;
        self.start_yaw = self.yaw;
        self.start_pitch = self.pitch;
        self.grab_dx = initial_dx;
        self.grab_dy = initial_dy;
        self.vel_yaw = 0.0;
        self.vel_pitch = 0.0;
        self.last_step_time = now_secs;
    }

    /// Updates 3D yaw & pitch from pointer drag delta `(dx, dy)` in points.
    pub fn update_drag(&mut self, dx: f32, dy: f32) {
        if !self.dragging {
            return;
        }
        let rel_x = dx - self.grab_dx;
        let rel_y = dy - self.grab_dy;
        self.yaw = self.start_yaw + rel_x * Self::YAW_PER_PX;
        self.pitch = (self.start_pitch - rel_y * Self::PITCH_PER_PX)
            .clamp(-Self::MAX_PITCH, Self::MAX_PITCH);
    }

    /// Ends the drag, wrapping yaw to the shortest return path and applying throw velocity.
    pub fn end_drag(&mut self, vx: f32, vy: f32, now_secs: f32) {
        if !self.dragging {
            return;
        }
        self.dragging = false;
        self.last_drag_end = now_secs;
        self.last_step_time = now_secs;
        // Wrap yaw into [-pi, pi] so a full spin springs home along the shortest arc.
        let pi = std::f32::consts::PI;
        self.yaw = (self.yaw + pi).rem_euclid(std::f32::consts::TAU) - pi;
        self.vel_yaw = (vx * 0.0045).clamp(-6.5, 6.5);
        self.vel_pitch = (-vy * 0.0038).clamp(-4.5, 4.5);
    }

    /// Advances the spring-back physics toward resting `(0, 0)` perspective.
    pub fn step(&mut self, now_secs: f32, reduced_motion: bool) {
        let dt = if self.last_step_time < 0.0 {
            0.0
        } else {
            (now_secs - self.last_step_time).clamp(0.0, 0.08)
        };
        self.last_step_time = now_secs;

        if self.dragging {
            return;
        }
        if !self.is_active() {
            self.yaw = 0.0;
            self.pitch = 0.0;
            self.vel_yaw = 0.0;
            self.vel_pitch = 0.0;
            return;
        }
        if reduced_motion {
            self.yaw = 0.0;
            self.pitch = 0.0;
            self.vel_yaw = 0.0;
            self.vel_pitch = 0.0;
            return;
        }
        if dt <= 0.0 {
            return;
        }

        // Mildly underdamped tactile spring (stiffness 44, damping 9.2).
        const STIFFNESS: f32 = 44.0;
        const DAMPING: f32 = 9.2;
        let ay = -self.yaw * STIFFNESS - self.vel_yaw * DAMPING;
        let ap = -self.pitch * STIFFNESS - self.vel_pitch * DAMPING;
        self.vel_yaw += ay * dt;
        self.vel_pitch += ap * dt;
        self.yaw += self.vel_yaw * dt;
        self.pitch = (self.pitch + self.vel_pitch * dt).clamp(-1.52, 1.52);

        if !self.is_active() {
            self.yaw = 0.0;
            self.pitch = 0.0;
            self.vel_yaw = 0.0;
            self.vel_pitch = 0.0;
        }
    }

    /// Applies the interactive 3D orbit offset onto an animated [`AvatarPose`].
    pub fn apply_to_pose(&self, pose: &mut AvatarPose) {
        if !self.is_active() {
            return;
        }
        pose.yaw += self.yaw;
        pose.pitch = (pose.pitch + self.pitch).clamp(-1.52, 1.52);
        if self.dragging {
            pose.roll *= 0.25;
            pose.scale_x *= 1.04;
            pose.scale_y *= 1.04;
        }
    }
}

/// Shared responder claim predicate that promotes pointer drags (> 4.5px) into 3D orbit.
pub fn claim_avatar_orbit_drag(req: &ClaimRequest) {
    let dist = req
        .event
        .gesture
        .delta
        .x
        .0
        .hypot(req.event.gesture.delta.y.0);
    if dist > AVATAR_DRAG_SLOP_PX {
        req.claim();
    }
}

#[derive(Debug, Clone, Copy)]
struct LiveTransition {
    prev: AvatarMotionState,
    curr: AvatarMotionState,
    changed_at: f32,
}

fn transition_store() -> &'static Mutex<HashMap<String, LiveTransition>> {
    static STORE: OnceLock<Mutex<HashMap<String, LiveTransition>>> = OnceLock::new();
    STORE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn orbit_store() -> &'static Mutex<HashMap<String, AvatarOrbitDrag>> {
    static STORE: OnceLock<Mutex<HashMap<String, AvatarOrbitDrag>>> = OnceLock::new();
    STORE.get_or_init(|| Mutex::new(HashMap::new()))
}

const MAX_TRANSITION_ENTRIES: usize = 64;
const TRANSITION_BLEND_DURATION: f32 = 0.34;
const MAX_ORBIT_ENTRIES: usize = 64;

fn with_orbit_state_in<R>(
    map: &mut HashMap<String, AvatarOrbitDrag>,
    key: &str,
    f: impl FnOnce(&mut AvatarOrbitDrag) -> R,
) -> R {
    if let Some(entry) = map.get_mut(key) {
        return f(entry);
    }
    if map.len() >= MAX_ORBIT_ENTRIES {
        map.retain(|_, v| v.is_active());
        while map.len() >= MAX_ORBIT_ENTRIES {
            let Some(evict_key) = map
                .iter()
                .min_by(|a, b| {
                    a.1.dragging
                        .cmp(&b.1.dragging)
                        .then_with(|| a.1.last_step_time.total_cmp(&b.1.last_step_time))
                        .then_with(|| a.0.cmp(b.0))
                })
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            map.remove(&evict_key);
        }
    }
    let entry = map.entry(key.to_string()).or_default();
    f(entry)
}

fn with_orbit_state_in_mutex<R>(
    store: &Mutex<HashMap<String, AvatarOrbitDrag>>,
    key: &str,
    f: impl FnOnce(&mut AvatarOrbitDrag) -> R,
) -> R {
    let mut map = store
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    with_orbit_state_in(&mut map, key, f)
}

pub(crate) fn with_orbit_state<R>(key: &str, f: impl FnOnce(&mut AvatarOrbitDrag) -> R) -> R {
    with_orbit_state_in_mutex(orbit_store(), key, f)
}

fn apply_blended_transition(
    entry: &mut LiveTransition,
    target: AvatarMotionState,
    now_secs: f32,
) -> (Option<AvatarMotionState>, f32) {
    if entry.curr != target {
        entry.prev = entry.curr;
        entry.curr = target;
        entry.changed_at = now_secs;
    } else if now_secs < entry.changed_at {
        // Guard against any clock reset or backward timestamp jump freezing a
        // previous motion state (such as `Thinking` dots) indefinitely at t=0.
        entry.prev = target;
        entry.changed_at = now_secs - TRANSITION_BLEND_DURATION;
    }
    let dt = (now_secs - entry.changed_at).max(0.0);
    if entry.prev != entry.curr && dt < TRANSITION_BLEND_DURATION {
        (
            Some(entry.prev),
            (dt / TRANSITION_BLEND_DURATION).clamp(0.0, 1.0),
        )
    } else {
        (None, 1.0)
    }
}

fn evaluate_blended_transition_in(
    map: &mut HashMap<String, LiveTransition>,
    key: &str,
    target: AvatarMotionState,
    now_secs: f32,
) -> (Option<AvatarMotionState>, f32) {
    if let Some(entry) = map.get_mut(key) {
        return apply_blended_transition(entry, target, now_secs);
    }
    if map.len() >= MAX_TRANSITION_ENTRIES {
        map.retain(|_, v| {
            v.prev != v.curr
                && (now_secs - v.changed_at) >= 0.0
                && (now_secs - v.changed_at) < TRANSITION_BLEND_DURATION
        });
        while map.len() >= MAX_TRANSITION_ENTRIES {
            let Some(oldest_key) = map
                .iter()
                .min_by(|a, b| {
                    a.1.changed_at
                        .total_cmp(&b.1.changed_at)
                        .then_with(|| a.0.cmp(b.0))
                })
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            map.remove(&oldest_key);
        }
    }
    map.insert(
        key.to_string(),
        LiveTransition {
            prev: target,
            curr: target,
            changed_at: now_secs - TRANSITION_BLEND_DURATION,
        },
    );
    (None, 1.0)
}

fn evaluate_blended_transition_in_mutex(
    store: &Mutex<HashMap<String, LiveTransition>>,
    key: &str,
    target: AvatarMotionState,
    now_secs: f32,
) -> (Option<AvatarMotionState>, f32) {
    let mut map = store
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    evaluate_blended_transition_in(&mut map, key, target, now_secs)
}

fn evaluate_blended_transition(
    key: &str,
    target: AvatarMotionState,
    now_secs: f32,
) -> (Option<AvatarMotionState>, f32) {
    evaluate_blended_transition_in_mutex(transition_store(), key, target, now_secs)
}

#[inline]
fn avatar_rgba_to_hsla(c: AvatarRgba) -> Hsla {
    let a = (c.a.clamp(0.0, 1.0) * 255.0).round() as u32;
    let packed = ((c.r as u32) << 24) | ((c.g as u32) << 16) | ((c.b as u32) << 8) | a;
    rgba(packed).into()
}

/// Translates a projected [`AvatarFrame`] into direct NSH Canvas [`Painter`]
/// commands with zero string allocations per frame.
pub fn paint_avatar_frame(frame: &AvatarFrame, size_px: f32, include_badge: bool) -> Painter {
    paint_avatar_frame_into(Painter::new(), frame, 0.0, 0.0, size_px, include_badge)
}

/// Paints a projected [`AvatarFrame`] into an existing [`Painter`] at `(x, y)`
/// scaled to `size_px × size_px`.
pub fn paint_avatar_frame_into(
    p: Painter,
    frame: &AvatarFrame,
    x: f32,
    y: f32,
    size_px: f32,
    include_badge: bool,
) -> Painter {
    paint_avatar_frame_with_outline_into(p, frame, x, y, size_px, include_badge, None, true)
}

/// Paints a projected [`AvatarFrame`] into an existing [`Painter`] at `(x, y)`
/// scaled to `size_px × size_px`, optionally surrounded by a shape-hugging
/// cutout outline for overlapping group avatar clusters.
#[allow(clippy::too_many_arguments)]
fn paint_avatar_frame_with_outline_into(
    p: Painter,
    frame: &AvatarFrame,
    x: f32,
    y: f32,
    size_px: f32,
    include_badge: bool,
    outline: Option<(Hsla, f32)>,
    shrink_for_outline: bool,
) -> Painter {
    let (pad, span) = match outline {
        Some((_, w)) if shrink_for_outline && w > 0.1 => {
            let pad = (w * 0.75).clamp(4.0, 18.0);
            (pad, 100.0 + pad * 2.0)
        }
        _ => (0.0, 100.0),
    };
    let scale = (size_px / span).max(0.05);
    let mut p = p
        .save()
        .translate(x + pad * scale, y + pad * scale)
        .scale(scale, scale);

    if include_badge {
        p = p
            .begin_path()
            .arc(50.0, 50.0, 48.0, 0.0, std::f32::consts::TAU)
            .close_path()
            .fill_color(avatar_rgba_to_hsla(frame.palette.badge_bg))
            .fill()
            .stroke_color(avatar_rgba_to_hsla(frame.palette.badge_border))
            .line_width(1.8)
            .stroke();
    }

    for ribbon in &frame.back_ribbons {
        p = paint_ribbon(p, ribbon);
    }

    if let Some((outline_color, outline_width)) = outline.filter(|(_, w)| *w > 0.1) {
        for slice in &frame.slices {
            if slice.loops.is_empty() {
                continue;
            }
            p = p.begin_path();
            for poly in &slice.loops {
                if poly.len() < 3 {
                    continue;
                }
                p = p.move_to(poly[0][0], poly[0][1]);
                for pt in &poly[1..] {
                    p = p.line_to(pt[0], pt[1]);
                }
                p = p.close_path();
            }
            p = p
                .fill_color(outline_color)
                .fill()
                .stroke_color(outline_color)
                .line_width(outline_width)
                .line_cap(LineCap::Round)
                .line_join(LineJoin::Round)
                .stroke();
        }
    }

    for slice in &frame.slices {
        if slice.loops.is_empty() {
            continue;
        }
        p = p.begin_path();
        for poly in &slice.loops {
            if poly.len() < 3 {
                continue;
            }
            p = p.move_to(poly[0][0], poly[0][1]);
            for pt in &poly[1..] {
                p = p.line_to(pt[0], pt[1]);
            }
            p = p.close_path();
        }
        let rule = match slice.fill_rule {
            SliceFillRule::NonZero => FillRule::NonZero,
            SliceFillRule::EvenOdd => FillRule::EvenOdd,
        };
        if let Some(grad) = slice.gradient {
            let center = point(px(grad.center[0]), px(grad.center[1]));
            let radial = CanvasGradient::radial(center, px(0.0), center, px(grad.radius.max(1.0)))
                .add_color_stop(percentage(0.0), avatar_rgba_to_hsla(grad.inner_color))
                .add_color_stop(percentage(0.56), avatar_rgba_to_hsla(grad.mid_color))
                .add_color_stop(percentage(1.0), avatar_rgba_to_hsla(grad.outer_color));
            p = p.fill_style(radial).fill_with(rule);
        } else {
            p = p
                .fill_color(avatar_rgba_to_hsla(slice.fill))
                .fill_with(rule);
        }
    }

    for eye in &frame.eyes {
        match eye {
            ProjectedEye::Filled {
                polygon,
                fill,
                catchlight,
            } => {
                if polygon.len() >= 3 {
                    p = p.begin_path().move_to(polygon[0][0], polygon[0][1]);
                    for pt in &polygon[1..] {
                        p = p.line_to(pt[0], pt[1]);
                    }
                    p = p.close_path().fill_color(avatar_rgba_to_hsla(*fill)).fill();
                }
                if let Some((cp, cr, col)) = catchlight {
                    p = p
                        .begin_path()
                        .arc(cp[0], cp[1], *cr, 0.0, std::f32::consts::TAU)
                        .close_path()
                        .fill_color(avatar_rgba_to_hsla(*col))
                        .fill();
                }
            }
            ProjectedEye::Stroked {
                points,
                stroke_width,
                stroke,
            } => {
                if points.len() >= 2 {
                    p = p.begin_path().move_to(points[0][0], points[0][1]);
                    for pt in &points[1..] {
                        p = p.line_to(pt[0], pt[1]);
                    }
                    p = p
                        .stroke_color(avatar_rgba_to_hsla(*stroke))
                        .line_width(*stroke_width)
                        .line_cap(LineCap::Round)
                        .line_join(LineJoin::Round)
                        .stroke();
                }
            }
        }
    }

    for ribbon in &frame.front_ribbons {
        p = paint_ribbon(p, ribbon);
    }

    p.restore()
}

fn paint_ribbon(mut p: Painter, ribbon: &ProjectedRibbon) -> Painter {
    if ribbon.points.len() < 2 {
        return p;
    }
    let p0 = ribbon.points[0];
    let p1 = ribbon.points[ribbon.points.len() - 1];
    let grad = CanvasGradient::linear(point(px(p0[0]), px(p0[1])), point(px(p1[0]), px(p1[1])))
        .add_color_stop(
            percentage(0.0),
            avatar_rgba_to_hsla(ribbon.start_color.with_alpha(ribbon.opacity)),
        )
        .add_color_stop(
            percentage(1.0),
            avatar_rgba_to_hsla(ribbon.end_color.with_alpha(ribbon.opacity)),
        );

    p = p.begin_path().move_to(p0[0], p0[1]);
    for pt in &ribbon.points[1..] {
        p = p.line_to(pt[0], pt[1]);
    }
    p.stroke_style(grad)
        .line_width(ribbon.stroke_width)
        .line_cap(LineCap::Round)
        .line_join(LineJoin::Round)
        .stroke()
}

/// Builds standalone volumetric SVG markup for compact avatars, message bubbles,
/// and clustered group avatars.
pub fn bot_avatar_svg(avatar: &BotAvatar, expression: BotExpressionState, dark: bool) -> String {
    render_bot_avatar_svg(avatar, expression, dark, 96)
}

fn resolve_idle_personality(silhouette_id: &str) -> BotIdlePersonality {
    gallery_presets()
        .into_iter()
        .find(|p| p.spec.id == silhouette_id)
        .map(|p| p.personality)
        .unwrap_or_default()
}

/// Renders a live 30fps animated frameless volumetric Bot avatar on a native NSH `canvas`.
///
/// Clicking the avatar triggers a brief joyful jump & arched-eye reaction.
/// Smoothly cross-fades across state changes (`Idle`, `Thinking`, `Working`,
/// `Blocked`, `Waiting`, `Paused`, `Done`) and automatically honors `reduce_motion()`.
pub fn bot_avatar_live(
    seed_key: &str,
    avatar: &BotAvatar,
    expression: BotExpressionState,
    size_px: f32,
    dark: bool,
    show_working_halo: bool,
    clock: AvatarLiveClock,
) -> impl IntoElement {
    render_bot_avatar_live(
        seed_key,
        avatar,
        expression,
        AvatarMotionState::from(expression),
        AvatarMood::Neutral,
        None,
        size_px,
        dark,
        show_working_halo,
        clock,
        true,
    )
}

/// Renders a live 30fps animated frameless volumetric Bot avatar with pointer
/// events disabled so an enclosing `button()` receives clicks cleanly.
pub fn bot_avatar_live_passive(
    seed_key: &str,
    avatar: &BotAvatar,
    expression: BotExpressionState,
    size_px: f32,
    dark: bool,
    show_working_halo: bool,
    clock: AvatarLiveClock,
) -> impl IntoElement {
    render_bot_avatar_live(
        seed_key,
        avatar,
        expression,
        AvatarMotionState::from(expression),
        AvatarMood::Neutral,
        None,
        size_px,
        dark,
        show_working_halo,
        clock,
        false,
    )
}

/// Renders a live 30fps passive volumetric Bot avatar driven by an explicit
/// conversation-level [`AvatarMotionState`], [`AvatarMood`], and optional [`GazeTarget`].
#[allow(clippy::too_many_arguments)]
pub fn bot_avatar_live_passive_motion(
    seed_key: &str,
    avatar: &BotAvatar,
    fallback_expression: BotExpressionState,
    motion_state: AvatarMotionState,
    base_mood: AvatarMood,
    gaze: Option<GazeTarget>,
    size_px: f32,
    dark: bool,
    show_working_halo: bool,
    clock: AvatarLiveClock,
) -> impl IntoElement {
    render_bot_avatar_live(
        seed_key,
        avatar,
        fallback_expression,
        motion_state,
        base_mood,
        gaze,
        size_px,
        dark,
        show_working_halo,
        clock,
        false,
    )
}

/// Renders a live 30fps passive volumetric Bot avatar whose [`AvatarMotionState`]
/// updates reactively in place (e.g. `Thinking` -> `Working`) without remounting
/// the canvas or restarting its smooth breathing aura.
#[allow(clippy::too_many_arguments)]
pub fn bot_avatar_live_passive_reactive_motion(
    seed_key: &str,
    avatar: &BotAvatar,
    motion_state: impl Fn() -> AvatarMotionState + 'static,
    base_mood: AvatarMood,
    gaze: Option<GazeTarget>,
    size_px: f32,
    dark: bool,
    show_working_halo: bool,
    clock: AvatarLiveClock,
) -> impl IntoElement {
    bot_avatar_live_passive_reactive_behavior(
        seed_key,
        avatar,
        move || (motion_state(), base_mood, gaze),
        size_px,
        dark,
        show_working_halo,
        clock,
    )
}

/// Renders a live 30fps passive volumetric Bot avatar whose full conversation
/// behavior (`AvatarMotionState`, `AvatarMood`, `Option<GazeTarget>`) updates
/// reactively in place inside the canvas painter without ever remounting the
/// avatar node or interrupting surrounding button transitions.
#[allow(clippy::too_many_arguments)]
pub fn bot_avatar_live_passive_reactive_behavior(
    seed_key: &str,
    avatar: &BotAvatar,
    behavior: impl Fn() -> (AvatarMotionState, AvatarMood, Option<GazeTarget>) + 'static,
    size_px: f32,
    dark: bool,
    show_working_halo: bool,
    clock: AvatarLiveClock,
) -> impl IntoElement {
    let behavior = std::rc::Rc::new(behavior);
    let pal = bot_palette(avatar.tile_color, dark);
    let mut root = view()
        .relative()
        .size(px(size_px))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .pointer_events(PointerEvents::None);

    if show_working_halo {
        let state_halo = behavior.clone();
        let halo_pad = 4.0_f32;
        let halo_size = size_px + halo_pad * 2.0;
        let accent = pal.accent;
        root = root.child(
            view()
                .absolute()
                .inset(px(-halo_pad))
                .size(px(halo_size))
                .pointer_events(PointerEvents::None)
                .child(
                    canvas(move || {
                        let (target_state, _, _) = state_halo();
                        let active = matches!(
                            target_state,
                            AvatarMotionState::Working | AvatarMotionState::Thinking
                        );
                        let mut p = Painter::new();
                        if !active {
                            return p;
                        }
                        let reduced = crate::effective_reduce_motion();
                        let t = clock.time_secs();
                        let center = halo_size * 0.5;
                        let base_r = size_px * 0.5 + 1.0;
                        let wave = if reduced {
                            0.5
                        } else {
                            let speed = if target_state == AvatarMotionState::Working {
                                3.1
                            } else {
                                2.1
                            };
                            0.5 + 0.5 * (t * speed).sin()
                        };
                        let outer_r = base_r + 1.2 + wave * 1.6;
                        let glow_alpha = 0.10 + wave * 0.14;
                        let ring_alpha = 0.24 + wave * 0.28;
                        p = p
                            .begin_path()
                            .arc(center, center, outer_r, 0.0, std::f32::consts::TAU)
                            .close_path()
                            .stroke_color(with_alpha(accent, glow_alpha))
                            .line_width(2.4)
                            .stroke()
                            .begin_path()
                            .arc(center, center, base_r + 0.6, 0.0, std::f32::consts::TAU)
                            .close_path()
                            .stroke_color(with_alpha(accent, ring_alpha))
                            .line_width(1.25)
                            .stroke();
                        p
                    })
                    .size(px(halo_size)),
                ),
        );
    }

    if let BotAvatarKind::Emoji { emoji } = &avatar.kind {
        return root.child(render_emoji_avatar_badge(
            emoji,
            avatar.tile_color,
            size_px,
            dark,
            None,
        ));
    }

    let spec = resolve_bot_silhouette(avatar);
    let personality = resolve_idle_personality(&spec.id);
    let volume = get_or_build_volume(&spec, DEFAULT_AVATAR_DEPTH);
    let palette = AvatarRenderPalette::from_bot_color(avatar.tile_color, dark);
    let seed = hash_seed(seed_key);
    let transition_key = format!(
        "c{}:reactive:{}:{seed_key}:{}",
        clock.clock_id,
        size_px.to_bits(),
        spec.id
    );

    root.child(
        canvas(move || {
            let reduced = crate::effective_reduce_motion();
            let t = clock.time_secs();
            clock.observe_repaint();
            let (target_state, base_mood, gaze) = behavior();
            let mood = if !reduced && t < clock.cheering_until.get() {
                AvatarMood::Cheering
            } else if !reduced && t < clock.happy_until.get() {
                AvatarMood::Happy
            } else {
                base_mood
            };
            let (pose_t, pose_seed) = if mood == AvatarMood::Cheering {
                (
                    (t - clock.cheering_started_at.get()).max(0.0),
                    clock.cheering_seed.get(),
                )
            } else {
                (t, seed)
            };
            let (prev_state, progress) = if reduced {
                (None, 1.0)
            } else {
                evaluate_blended_transition(&transition_key, target_state, t)
            };
            let curr_pose = compute_pose_with_personality(
                target_state,
                pose_t,
                pose_seed,
                mood,
                gaze,
                personality,
                reduced,
            );
            let pose = if let Some(prev) = prev_state {
                let prev_pose = compute_pose_with_personality(
                    prev,
                    pose_t,
                    pose_seed,
                    mood,
                    gaze,
                    personality,
                    reduced,
                );
                blend_poses(&prev_pose, &curr_pose, progress)
            } else {
                curr_pose
            };
            let frame = project_frame(&volume, &pose, palette);
            paint_avatar_frame(&frame, size_px, false)
        })
        .size(px(size_px)),
    )
}

#[allow(clippy::too_many_arguments)]
fn render_bot_avatar_live(
    seed_key: &str,
    avatar: &BotAvatar,
    expression: BotExpressionState,
    target_state: AvatarMotionState,
    base_mood: AvatarMood,
    gaze: Option<GazeTarget>,
    size_px: f32,
    dark: bool,
    show_working_halo: bool,
    clock: AvatarLiveClock,
    interactive: bool,
) -> impl IntoElement {
    let mut root = view()
        .relative()
        .size(px(size_px))
        .flex_shrink_0()
        .items_center()
        .justify_center();

    if !interactive {
        root = root.pointer_events(PointerEvents::None);
    }

    if matches!(avatar.kind, BotAvatarKind::Emoji { .. }) {
        return root.child(bot_avatar_circle(
            avatar,
            expression,
            size_px,
            dark,
            show_working_halo,
        ));
    }

    let spec = resolve_bot_silhouette(avatar);
    let personality = resolve_idle_personality(&spec.id);
    let volume = get_or_build_volume(&spec, DEFAULT_AVATAR_DEPTH);
    let palette = AvatarRenderPalette::from_bot_color(avatar.tile_color, dark);
    let pal = bot_palette(avatar.tile_color, dark);
    let seed = hash_seed(seed_key);
    let transition_key = format!(
        "c{}:{}:{}:{seed_key}:{}",
        clock.clock_id,
        interactive as u8,
        size_px.to_bits(),
        spec.id
    );
    let orbit_key = format!("live:c{}:{seed_key}:{}", clock.clock_id, spec.id);
    let is_working = show_working_halo
        && matches!(
            target_state,
            AvatarMotionState::Working | AvatarMotionState::Thinking
        );

    if interactive {
        let press_key = orbit_key.clone();
        let grant_key = orbit_key.clone();
        let move_key = orbit_key.clone();
        let release_key = orbit_key.clone();
        let terminate_key = orbit_key.clone();

        root = root
            .cursor(Cursor::Grab)
            .claim_touches(TouchClaim::on_move().ask(claim_avatar_orbit_drag))
            .keep_touches(true)
            .on_responder_grant(move |ev: &ResponderEvent| {
                let now = clock.peek_time_secs();
                with_orbit_state(&grant_key, |o| {
                    o.begin_drag(ev.gesture.delta.x.0, ev.gesture.delta.y.0, now);
                });
                clock.trigger_repaint();
            })
            .on_responder_move(move |ev: &ResponderEvent| {
                with_orbit_state(&move_key, |o| {
                    o.update_drag(ev.gesture.delta.x.0, ev.gesture.delta.y.0);
                });
                clock.trigger_repaint();
            })
            .on_responder_release(move |ev: &ResponderEvent| {
                let now = clock.peek_time_secs();
                with_orbit_state(&release_key, |o| {
                    o.end_drag(ev.gesture.vx, ev.gesture.vy, now);
                });
                clock.trigger_repaint();
            })
            .on_responder_terminate(move |ev: &ResponderEvent| {
                let now = clock.peek_time_secs();
                with_orbit_state(&terminate_key, |o| {
                    o.end_drag(ev.gesture.vx, ev.gesture.vy, now);
                });
                clock.trigger_repaint();
            })
            .on_press(move || {
                let now = clock.peek_time_secs();
                let dragged = with_orbit_state(&press_key, |o| o.recently_dragged(now));
                if !dragged {
                    clock.trigger_happy();
                }
            });
    }

    let paint_orbit_key = orbit_key;

    root = root
        .child(when(
            move || is_working,
            move || {
                view()
                    .absolute()
                    .inset(px(-3.0))
                    .rounded_full()
                    .border_2()
                    .border_color(pal.accent)
                    .opacity(0.6)
                    .animate_ping()
            },
        ))
        .child(
            canvas(move || {
                let reduced = crate::effective_reduce_motion();
                let t = clock.time_secs();
                clock.observe_repaint();
                let mood = if !reduced && t < clock.cheering_until.get() {
                    AvatarMood::Cheering
                } else if !reduced && t < clock.happy_until.get() {
                    AvatarMood::Happy
                } else {
                    base_mood
                };
                let (pose_t, pose_seed) = if mood == AvatarMood::Cheering {
                    (
                        (t - clock.cheering_started_at.get()).max(0.0),
                        clock.cheering_seed.get(),
                    )
                } else {
                    (t, seed)
                };
                let (prev_state, progress) = if reduced {
                    (None, 1.0)
                } else {
                    evaluate_blended_transition(&transition_key, target_state, t)
                };
                let curr_pose = compute_pose_with_personality(
                    target_state,
                    pose_t,
                    pose_seed,
                    mood,
                    gaze,
                    personality,
                    reduced,
                );
                let mut pose = if let Some(prev) = prev_state {
                    let prev_pose = compute_pose_with_personality(
                        prev,
                        pose_t,
                        pose_seed,
                        mood,
                        gaze,
                        personality,
                        reduced,
                    );
                    blend_poses(&prev_pose, &curr_pose, progress)
                } else {
                    curr_pose
                };
                if interactive {
                    with_orbit_state(&paint_orbit_key, |o| {
                        o.step(t, reduced);
                        o.apply_to_pose(&mut pose);
                    });
                }
                let frame = project_frame(&volume, &pose, palette);
                paint_avatar_frame(&frame, size_px, false)
            })
            .size(px(size_px)),
        );

    root
}

/// Projects a crisp static volumetric [`AvatarFrame`] for a non-Emoji Bot avatar.
fn project_static_avatar_frame(
    avatar: &BotAvatar,
    expression: BotExpressionState,
    dark: bool,
) -> AvatarFrame {
    let spec = resolve_bot_silhouette(avatar);
    let volume = get_or_build_volume(&spec, DEFAULT_AVATAR_DEPTH);
    let state = AvatarMotionState::from(expression);
    let pose = compute_static_pose(state, AvatarMood::Neutral, None);
    let palette = AvatarRenderPalette::from_bot_color(avatar.tile_color, dark);
    project_frame(&volume, &pose, palette)
}

/// Renders an Emoji Bot avatar synchronously as a native circular badge so it
/// paints on Frame 0 with zero deferred SVG decoding.
fn render_emoji_avatar_badge(
    emoji: &str,
    tile_color: BotAvatarColor,
    size_px: f32,
    dark: bool,
    outline: Option<(Hsla, f32)>,
) -> View {
    let palette = AvatarRenderPalette::from_bot_color(tile_color, dark);
    let inner_size = match outline {
        Some((_, w)) if w > 0.1 => (size_px - w * 2.0).max(12.0),
        _ => size_px,
    };
    let border_w = (inner_size * 0.018).max(1.0);
    let badge = view()
        .size(px(inner_size))
        .rounded_full()
        .bg(avatar_rgba_to_hsla(palette.badge_bg))
        .border(px(border_w))
        .border_color(avatar_rgba_to_hsla(palette.badge_border))
        .items_center()
        .justify_center()
        .child(text(emoji.to_string()).text_size(px((inner_size * 0.46).max(10.0))));
    if let Some((outline_color, w)) = outline.filter(|(_, w)| *w > 0.1) {
        view()
            .size(px(size_px))
            .rounded_full()
            .bg(outline_color)
            .p(px(w))
            .items_center()
            .justify_center()
            .child(badge)
    } else {
        badge
    }
}

/// Renders a crisp static frameless volumetric Bot avatar synchronously on
/// Frame 0 via native NSH `canvas` (or native circular badge for Emoji avatars),
/// avoiding deferred SVG image decode blank frames.
pub fn bot_avatar_circle(
    avatar: &BotAvatar,
    expression: BotExpressionState,
    size_px: f32,
    dark: bool,
    show_working_halo: bool,
) -> impl IntoElement {
    let pal = bot_palette(avatar.tile_color, dark);
    let is_working = show_working_halo && matches!(expression, BotExpressionState::Working);

    let avatar_el = if let BotAvatarKind::Emoji { emoji } = &avatar.kind {
        render_emoji_avatar_badge(emoji, avatar.tile_color, size_px, dark, None).into_element()
    } else {
        let frame = project_static_avatar_frame(avatar, expression, dark);
        canvas(move || paint_avatar_frame(&frame, size_px, false))
            .size(px(size_px))
            .into_element()
    };

    view()
        .relative()
        .size(px(size_px))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .child(when(
            move || is_working,
            move || {
                let mut ring = view()
                    .absolute()
                    .inset(px(-3.0))
                    .rounded_full()
                    .border_2()
                    .border_color(pal.accent)
                    .opacity(0.55);
                if !crate::effective_reduce_motion() {
                    ring = ring.animate_ping();
                }
                ring
            },
        ))
        .child(avatar_el)
}

/// Renders a stacked overlapping group avatar (up to 3 member Bots) synchronously
/// on Frame 0 with crisp shape-hugging background-colored cutout outlines
/// separating overlapping members.
pub fn bot_group_avatar(
    members: &[(BotAvatar, BotExpressionState)],
    size_px: f32,
    cutout_bg: Hsla,
    dark: bool,
) -> impl IntoElement {
    let mut container = view().relative().size(px(size_px)).flex_shrink_0();

    if members.is_empty() {
        return container
            .rounded_full()
            .bg_linear_to_br()
            .gradient_from(rgb(0x818CF8))
            .gradient_to(rgb(0x4F46E5))
            .items_center()
            .justify_center()
            .child(
                svg(crate::icons::users())
                    .size(px(size_px * 0.48))
                    .text_color(rgb(0xFFFFFF)),
            );
    }

    if members.len() == 1 {
        let (av, exp) = &members[0];
        return container.child(bot_avatar_circle(av, *exp, size_px, dark, false));
    }

    // Keep stroke crisp across compact (30-42px) and header (64px) sizes.
    let outline_width = if size_px <= 44.0 { 15.0 } else { 11.0 };

    let sub = if members.len() == 2 {
        (size_px * 0.66).round()
    } else {
        (size_px * 0.62).round()
    };

    // Up to 3 members arranged in a balanced overlapping diagonal (2) or
    // tight triangle (3: top-center behind, bottom-left & bottom-right in front).
    let positions: &[(f32, f32)] = if members.len() == 2 {
        &[
            (0.0, 0.0),
            ((size_px - sub).max(0.0), (size_px - sub).max(0.0)),
        ]
    } else {
        &[
            (((size_px - sub) * 0.5).max(0.0), 0.0),
            (0.0, (size_px - sub).max(0.0)),
            ((size_px - sub).max(0.0), (size_px - sub).max(0.0)),
        ]
    };

    let visible_count = members.len().min(positions.len());
    let all_volumetric = members[..visible_count]
        .iter()
        .all(|(av, _)| !matches!(av.kind, BotAvatarKind::Emoji { .. }));

    if all_volumetric {
        let frames: Vec<(f32, f32, AvatarFrame)> = positions
            .iter()
            .take(visible_count)
            .enumerate()
            .map(|(idx, (x, y))| {
                let (av, exp) = &members[idx];
                (*x, *y, project_static_avatar_frame(av, *exp, dark))
            })
            .collect();
        return container.child(
            canvas(move || {
                let mut p = Painter::new();
                for (x, y, frame) in &frames {
                    p = paint_avatar_frame_with_outline_into(
                        p,
                        frame,
                        *x,
                        *y,
                        sub,
                        false,
                        Some((cutout_bg, outline_width)),
                        true,
                    );
                }
                p
            })
            .size(px(size_px)),
        );
    }

    let emoji_outline_px = if size_px <= 44.0 { 2.0 } else { 2.5 };
    for (idx, (x, y)) in positions.iter().take(visible_count).enumerate() {
        let (av, exp) = &members[idx];
        let member_el = if let BotAvatarKind::Emoji { emoji } = &av.kind {
            render_emoji_avatar_badge(
                emoji,
                av.tile_color,
                sub,
                dark,
                Some((cutout_bg, emoji_outline_px)),
            )
            .into_element()
        } else {
            let frame = project_static_avatar_frame(av, *exp, dark);
            canvas(move || {
                paint_avatar_frame_with_outline_into(
                    Painter::new(),
                    &frame,
                    0.0,
                    0.0,
                    sub,
                    false,
                    Some((cutout_bg, outline_width)),
                    true,
                )
            })
            .size(px(sub))
            .into_element()
        };
        container = container.child(
            view()
                .absolute()
                .left(px(*x))
                .top(px(*y))
                .size(px(sub))
                .child(member_el),
        );
    }

    container
}

fn parse_avatar_color_str(raw: &str) -> Option<BotAvatarColor> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    match trimmed.to_ascii_lowercase().as_str() {
        "slate" => return Some(BotAvatarColor::Slate),
        "indigo" => return Some(BotAvatarColor::Indigo),
        "sky" => return Some(BotAvatarColor::Sky),
        "teal" => return Some(BotAvatarColor::Teal),
        "emerald" => return Some(BotAvatarColor::Emerald),
        "amber" => return Some(BotAvatarColor::Amber),
        "coral" => return Some(BotAvatarColor::Coral),
        "rose" => return Some(BotAvatarColor::Rose),
        "plum" => return Some(BotAvatarColor::Plum),
        "obsidian" => return Some(BotAvatarColor::Obsidian),
        "monochrome" => return Some(BotAvatarColor::Monochrome),
        _ => {}
    }
    let rgb = BotAvatarColor::parse_rgb_code(trimmed)?;
    if let Some(preset) = BotAvatarColor::ALL.into_iter().find(|c| c.rgb() == rgb) {
        return Some(preset);
    }
    Some(BotAvatarColor::Custom {
        r: rgb.0,
        g: rgb.1,
        b: rgb.2,
    })
}

/// Resolves a remote peer Bot (or any Bot missing local status metadata) into a
/// deterministic procedural 3D volumetric [`BotAvatar`].
pub fn resolve_peer_bot_avatar(
    seed_key: &str,
    summary: Option<&DiscoverablePeerBotSummary>,
) -> BotAvatar {
    if let Some(avatar) = summary.and_then(|s| s.avatar.clone()) {
        return avatar;
    }
    let presets = gallery_presets();
    let seed = hash_seed(seed_key);
    let preset = summary
        .and_then(|s| s.avatar_id.as_deref())
        .and_then(|id| presets.iter().find(|p| p.spec.id == id))
        .or_else(|| presets.get((seed as usize) % presets.len().max(1)));

    let (spec, default_color) = match preset {
        Some(p) => (p.spec.clone(), p.default_color),
        None => (
            resolve_bot_silhouette(&BotAvatar::default()),
            BotAvatarColor::Indigo,
        ),
    };
    let tile_color = summary
        .and_then(|s| s.avatar_color.as_deref())
        .and_then(parse_avatar_color_str)
        .unwrap_or(default_color);

    BotAvatar {
        kind: BotAvatarKind::Silhouette { spec },
        tile_color,
        outfit: None,
        revision: 1,
    }
}

/// Resolves any Group Room Bot sender (local Bot, federated remote peer Bot, or
/// historical sender without live status) into a procedural 3D volumetric [`BotAvatar`].
pub fn resolve_room_sender_avatar(
    snap: &crate::bridge::BotSpaceSnapshot,
    bot_id: Option<&BotId>,
    instance_id: Option<&str>,
    fallback_label: &str,
) -> BotAvatar {
    if let (Some(inst), Some(bid)) = (instance_id.filter(|s| !s.trim().is_empty()), bot_id) {
        let summary = snap
            .remote_peer_bots
            .get(inst)
            .and_then(|bots| bots.iter().find(|b| &b.bot_id == bid));
        let seed_key = format!("peer:{inst}:{}", bid.as_str());
        return resolve_peer_bot_avatar(&seed_key, summary);
    }

    if let Some(bid) = bot_id {
        if let Some(st) = snap.statuses.iter().find(|s| &s.bot.id == bid) {
            return st.bot.avatar.clone();
        }
        let remote_summary = snap
            .remote_peer_bots
            .values()
            .flat_map(|bots| bots.iter())
            .find(|b| &b.bot_id == bid);
        return resolve_peer_bot_avatar(bid.as_str(), remote_summary);
    }

    resolve_peer_bot_avatar(fallback_label, None)
}

/// Resolves a Group Room's up-to-3 displayed 3D troupe members (both local and
/// federated remote peer Bots, with the lead Bot placed front-center when 3+
/// members are present) together with their live motion states.
pub fn resolve_room_troupe_members_and_states(
    snap: &crate::bridge::BotSpaceSnapshot,
    room: &BotRoomRecord,
    user_is_typing: bool,
) -> (Vec<GroupTroupeMember>, Vec<GroupTroupeMemberState>) {
    let status_by_id: HashMap<&BotId, &BotStatusSnapshot> =
        snap.statuses.iter().map(|s| (&s.bot.id, s)).collect();
    let peer_online_by_id: HashMap<&str, bool> = snap
        .peer_instances
        .iter()
        .map(|p| (p.instance_id.as_str(), p.online))
        .collect();

    let mut streaming_state_by_bot: HashMap<&BotId, AvatarMotionState> = HashMap::new();
    for reply in snap
        .room_streaming_replies
        .iter()
        .filter(|r| r.room_id == room.id)
    {
        let phase_state = if reply.text.trim().is_empty() {
            AvatarMotionState::Thinking
        } else {
            AvatarMotionState::Working
        };
        streaming_state_by_bot.insert(&reply.bot_id, phase_state);
    }

    let mut candidates: Vec<(GroupTroupeMember, GroupTroupeMemberState, bool)> = Vec::new();
    for member_ref in room.effective_member_refs() {
        let is_lead = member_ref.is_local() && member_ref.bot_id == room.lead_bot_id;
        if member_ref.is_local() {
            let Some(st) = status_by_id.get(&member_ref.bot_id) else {
                continue;
            };
            let motion_state = if let Some(&stream_state) = streaming_state_by_bot.get(&st.bot.id) {
                stream_state
            } else if st.bot.paused || matches!(st.expression, BotExpressionState::Paused) {
                AvatarMotionState::Paused
            } else if !st.needs_you.is_empty()
                || matches!(st.expression, BotExpressionState::NeedsYou)
            {
                AvatarMotionState::Blocked
            } else if matches!(st.expression, BotExpressionState::Working)
                || !st.active_workers.is_empty()
            {
                AvatarMotionState::Working
            } else {
                AvatarMotionState::from(st.expression)
            };
            let mood = if motion_state == AvatarMotionState::Idle && user_is_typing {
                AvatarMood::Eager
            } else {
                AvatarMood::Neutral
            };
            candidates.push((
                GroupTroupeMember {
                    seed_key: st.bot.id.as_str().to_string(),
                    avatar: st.bot.avatar.clone(),
                },
                GroupTroupeMemberState { motion_state, mood },
                is_lead,
            ));
        } else if let Some(inst) = member_ref.instance_id.as_deref() {
            let summary = snap
                .remote_peer_bots
                .get(inst)
                .and_then(|bots| bots.iter().find(|b| b.bot_id == member_ref.bot_id));
            let seed_key = format!("peer:{inst}:{}", member_ref.bot_id.as_str());
            let avatar = resolve_peer_bot_avatar(&seed_key, summary);
            let peer_online = peer_online_by_id.get(inst).copied().unwrap_or(false);
            let is_paused = summary.is_some_and(|s| s.paused);
            let motion_state =
                if let Some(&stream_state) = streaming_state_by_bot.get(&member_ref.bot_id) {
                    stream_state
                } else if !peer_online || is_paused {
                    AvatarMotionState::Paused
                } else {
                    AvatarMotionState::Idle
                };
            let mood = if motion_state == AvatarMotionState::Idle && user_is_typing {
                AvatarMood::Eager
            } else {
                AvatarMood::Neutral
            };
            candidates.push((
                GroupTroupeMember { seed_key, avatar },
                GroupTroupeMemberState { motion_state, mood },
                false,
            ));
        }
    }

    let lead_index = candidates.iter().position(|(_, _, is_lead)| *is_lead);
    let ordered = order_group_troupe_indices(candidates.len(), lead_index);
    let mut members = Vec::with_capacity(ordered.len());
    let mut states = Vec::with_capacity(ordered.len());
    for idx in ordered {
        let (member, state, _) = &candidates[idx];
        members.push(member.clone());
        states.push(*state);
    }
    (members, states)
}

/// Renders a passive frameless 3D volumetric Bot avatar whose live 30fps
/// animation can be toggled reactively without unmounting the canvas node.
///
/// When `is_live()` returns `true` (e.g. recent visible messages in a group
/// chat), the canvas subscribes to `clock` and animates smoothly in 3D; when
/// `is_live()` returns `false` (older off-screen history), it paints a crisp
/// volumetric static frame without subscribing to 30fps ticks.
#[allow(clippy::too_many_arguments)]
pub fn bot_avatar_live_passive_togglable(
    seed_key: &str,
    avatar: &BotAvatar,
    expression: BotExpressionState,
    is_live: impl Fn() -> bool + 'static,
    size_px: f32,
    dark: bool,
    clock: AvatarLiveClock,
) -> impl IntoElement {
    let root = view()
        .relative()
        .size(px(size_px))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .pointer_events(PointerEvents::None);

    if let BotAvatarKind::Emoji { emoji } = &avatar.kind {
        return root.child(render_emoji_avatar_badge(
            emoji,
            avatar.tile_color,
            size_px,
            dark,
            None,
        ));
    }

    let spec = resolve_bot_silhouette(avatar);
    let personality = resolve_idle_personality(&spec.id);
    let volume = get_or_build_volume(&spec, DEFAULT_AVATAR_DEPTH);
    let palette = AvatarRenderPalette::from_bot_color(avatar.tile_color, dark);
    let seed = hash_seed(seed_key);
    let motion_state = AvatarMotionState::from(expression);

    root.child(
        canvas(move || {
            let reduced = crate::effective_reduce_motion();
            let pose = if is_live() && !reduced {
                let t = clock.time_secs();
                compute_pose_with_personality(
                    motion_state,
                    t,
                    seed,
                    AvatarMood::Neutral,
                    None,
                    personality,
                    false,
                )
            } else {
                compute_static_pose(motion_state, AvatarMood::Neutral, None)
            };
            let frame = project_frame(&volume, &pose, palette);
            paint_avatar_frame(&frame, size_px, false)
        })
        .size(px(size_px)),
    )
}

/// Stable identity of one member rendered inside a live 3D side-by-side Group Troupe.
#[derive(Clone, PartialEq)]
pub struct GroupTroupeMember {
    pub seed_key: String,
    pub avatar: BotAvatar,
}

/// Live reactive motion state & emotional accent for one member in a Group Troupe.
#[derive(Clone, Copy, PartialEq)]
pub struct GroupTroupeMemberState {
    pub motion_state: AvatarMotionState,
    pub mood: AvatarMood,
}

impl Default for GroupTroupeMemberState {
    fn default() -> Self {
        Self {
            motion_state: AvatarMotionState::Idle,
            mood: AvatarMood::Neutral,
        }
    }
}

/// Reactive behavior snapshot driving a [`bot_group_troupe_live_passive_reactive`] stage.
#[derive(Clone, PartialEq, Default)]
pub struct GroupTroupeBehavior {
    pub member_states: Vec<GroupTroupeMemberState>,
    /// Optional explicit shared focal point (e.g. downward toward composer while
    /// typing, or toward the user's pointer while hovering). When `None`, the
    /// troupe smoothly tracks a shared ambient focal point together.
    pub shared_gaze: Option<GazeTarget>,
}

/// Selects up to 3 member indices for side-by-side display, placing the lead
/// Bot in the prominent front-center slot when 3 or more members are present.
pub fn order_group_troupe_indices(len: usize, lead_index: Option<usize>) -> Vec<usize> {
    match len {
        0 => Vec::new(),
        1 => vec![0],
        2 => vec![0, 1],
        _ => {
            let center = lead_index.filter(|&idx| idx < len).unwrap_or(0);
            let mut sides = Vec::with_capacity(2);
            for idx in 0..len {
                if idx != center {
                    sides.push(idx);
                    if sides.len() == 2 {
                        break;
                    }
                }
            }
            vec![sides[0], center, sides[1]]
        }
    }
}

/// Paint-ordered slot geometry for a member inside a live 3D Group Troupe canvas.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct GroupTroupeSlot {
    pub member_idx: usize,
    pub x: f32,
    pub y: f32,
    pub size_px: f32,
    pub slot_norm_x: f32,
    pub is_front: bool,
}

/// Computes canvas width and paint-ordered slot geometry for 1..=3 Bots standing
/// side-by-side with airy, non-overlapping breathing space along a shared
/// baseline directly above a room-name capsule pill.
pub(crate) fn compute_group_troupe_layout(
    count: usize,
    height_px: f32,
) -> (f32, Vec<GroupTroupeSlot>) {
    // Visible silhouette bottoms sit at ~80.2% of `size_px` inside `0..100` viewBox.
    const VISIBLE_BOTTOM_RATIO: f32 = 0.802;
    let base_y = (height_px - 7.0).max(height_px * 0.78);

    match count {
        0 => (height_px, Vec::new()),
        1 => {
            let sz = (height_px * 0.96).round();
            let canvas_w = (sz + 14.0).round();
            let slot = GroupTroupeSlot {
                member_idx: 0,
                x: (canvas_w - sz) * 0.5,
                y: (base_y - VISIBLE_BOTTOM_RATIO * sz).max(0.0),
                size_px: sz,
                slot_norm_x: 0.0,
                is_front: true,
            };
            (canvas_w, vec![slot])
        }
        2 => {
            let sz_left = (height_px * 0.84).round();
            let sz_right = (height_px * 0.82).round();
            let step = (height_px * 0.64).round();
            let canvas_w = (step + sz_left.max(sz_right) + 14.0).round();
            let cx = canvas_w * 0.5;
            let left_x = cx - step * 0.5 - sz_left * 0.5;
            let right_x = cx + step * 0.5 - sz_right * 0.5;
            let slots = vec![
                GroupTroupeSlot {
                    member_idx: 1,
                    x: right_x,
                    y: (base_y - VISIBLE_BOTTOM_RATIO * sz_right).max(0.0),
                    size_px: sz_right,
                    slot_norm_x: 0.32,
                    is_front: false,
                },
                GroupTroupeSlot {
                    member_idx: 0,
                    x: left_x,
                    y: (base_y - VISIBLE_BOTTOM_RATIO * sz_left).max(0.0),
                    size_px: sz_left,
                    slot_norm_x: -0.32,
                    is_front: true,
                },
            ];
            (canvas_w, slots)
        }
        _ => {
            let center_sz = (height_px * 0.86).round();
            let side_sz = (height_px * 0.77).round();
            let dx = (height_px * 0.635).round();
            let canvas_w = (dx * 2.0 + side_sz + 14.0).round();
            let cx = canvas_w * 0.5;
            // Paint side teammates first, then front-center lead hero last.
            let slots = vec![
                GroupTroupeSlot {
                    member_idx: 0,
                    x: cx - dx - side_sz * 0.5,
                    y: (base_y - VISIBLE_BOTTOM_RATIO * side_sz).max(0.0),
                    size_px: side_sz,
                    slot_norm_x: -0.48,
                    is_front: false,
                },
                GroupTroupeSlot {
                    member_idx: 2,
                    x: cx + dx - side_sz * 0.5,
                    y: (base_y - VISIBLE_BOTTOM_RATIO * side_sz).max(0.0),
                    size_px: side_sz,
                    slot_norm_x: 0.48,
                    is_front: false,
                },
                GroupTroupeSlot {
                    member_idx: 1,
                    x: cx - center_sz * 0.5,
                    y: (base_y - VISIBLE_BOTTOM_RATIO * center_sz).max(0.0),
                    size_px: center_sz,
                    slot_norm_x: 0.0,
                    is_front: true,
                },
            ];
            (canvas_w, slots)
        }
    }
}

/// Applies gentle horizontal parallax for an explicit external gaze target
/// (e.g. pointer hover or composer typing) so side teammates converge naturally.
pub(crate) fn compute_group_member_gaze(focus: (f32, f32), slot_norm_x: f32) -> GazeTarget {
    GazeTarget {
        x: (focus.0 - slot_norm_x * 0.34).clamp(-0.88, 0.88),
        y: focus.1.clamp(-0.70, 0.70),
    }
}

/// Evaluates a natural, lively 3D pose for one Bot inside a side-by-side Group
/// Troupe using Vibex's full personality motion engine so every Bot breathes,
/// blinks, tilts, and reacts organically instead of staring in lockstep.
#[allow(clippy::too_many_arguments)]
pub(crate) fn compute_group_troupe_member_pose(
    motion_state: AvatarMotionState,
    mood: AvatarMood,
    explicit_gaze: Option<GazeTarget>,
    personality: BotIdlePersonality,
    member_seed: u32,
    t: f32,
    reduced_motion: bool,
) -> AvatarPose {
    if reduced_motion {
        return compute_static_pose(motion_state, mood, explicit_gaze);
    }

    compute_pose_with_personality(
        motion_state,
        t,
        member_seed,
        mood,
        explicit_gaze,
        personality,
        false,
    )
}

/// Renders a live 30fps side-by-side troupe of up to 3 volumetric 3D Bots
/// perched cleanly above a group-chat nameplate pill, each animating naturally
/// with its own 3D personality and responding gently to hover or typing.
#[allow(clippy::too_many_arguments)]
pub fn bot_group_troupe_live_passive_reactive(
    room_seed_key: &str,
    members: &[GroupTroupeMember],
    behavior: impl Fn() -> GroupTroupeBehavior + 'static,
    height_px: f32,
    dark: bool,
    clock: AvatarLiveClock,
) -> impl IntoElement {
    let visible_count = members.len().min(3);
    if visible_count == 0 {
        let badge_size = (height_px * 0.76).round();
        return view()
            .size(px(badge_size))
            .flex_shrink_0()
            .rounded_full()
            .bg_linear_to_br()
            .gradient_from(rgb(0x818CF8))
            .gradient_to(rgb(0x4F46E5))
            .items_center()
            .justify_center()
            .pointer_events(PointerEvents::None)
            .child(
                svg(crate::icons::users())
                    .size(px(badge_size * 0.48))
                    .text_color(rgb(0xFFFFFF)),
            );
    }

    let (canvas_w, slots) = compute_group_troupe_layout(visible_count, height_px);
    let visible_members = &members[..visible_count];
    let all_volumetric = visible_members
        .iter()
        .all(|m| !matches!(m.avatar.kind, BotAvatarKind::Emoji { .. }));

    if !all_volumetric {
        let behavior = std::rc::Rc::new(behavior);
        let mut container = view()
            .relative()
            .w(px(canvas_w))
            .h(px(height_px))
            .flex_shrink_0()
            .pointer_events(PointerEvents::None);
        for slot in slots {
            let member = &visible_members[slot.member_idx];
            let el: AnyElement = if let BotAvatarKind::Emoji { emoji } = &member.avatar.kind {
                render_emoji_avatar_badge(emoji, member.avatar.tile_color, slot.size_px, dark, None)
                    .into_element()
            } else {
                let beh = behavior.clone();
                let member_idx = slot.member_idx;
                let slot_norm_x = slot.slot_norm_x;
                bot_avatar_live_passive_reactive_behavior(
                    &format!("troupe:{room_seed_key}:{}", member.seed_key),
                    &member.avatar,
                    move || {
                        let b = beh();
                        let st = b.member_states.get(member_idx).copied().unwrap_or_default();
                        let gaze = b
                            .shared_gaze
                            .map(|g| compute_group_member_gaze((g.x, g.y), slot_norm_x));
                        (st.motion_state, st.mood, gaze)
                    },
                    slot.size_px,
                    dark,
                    false,
                    clock,
                )
                .into_element()
            };
            container = container.child(
                view()
                    .absolute()
                    .left(px(slot.x))
                    .top(px(slot.y))
                    .size(px(slot.size_px))
                    .child(el),
            );
        }
        return container;
    }

    struct PreparedTroupeSlot {
        slot: GroupTroupeSlot,
        volume: std::sync::Arc<vibex_ui::bot_avatar::AvatarVolume>,
        palette: AvatarRenderPalette,
        personality: BotIdlePersonality,
        member_seed: u32,
        transition_key: String,
    }

    let prepared: Vec<PreparedTroupeSlot> = slots
        .into_iter()
        .map(|slot| {
            let member = &visible_members[slot.member_idx];
            let spec = resolve_bot_silhouette(&member.avatar);
            let personality = resolve_idle_personality(&spec.id);
            let volume = get_or_build_volume(&spec, DEFAULT_AVATAR_DEPTH);
            let palette = AvatarRenderPalette::from_bot_color(member.avatar.tile_color, dark);
            let member_seed = hash_seed(&format!("{room_seed_key}:{}", member.seed_key));
            let transition_key = format!(
                "c{}:troupe:{room_seed_key}:{}:{}",
                clock.clock_id, member.seed_key, spec.id
            );
            PreparedTroupeSlot {
                slot,
                volume,
                palette,
                personality,
                member_seed,
                transition_key,
            }
        })
        .collect();

    view()
        .relative()
        .w(px(canvas_w))
        .h(px(height_px))
        .flex_shrink_0()
        .pointer_events(PointerEvents::None)
        .child(
            canvas(move || {
                let reduced = crate::effective_reduce_motion();
                let t = clock.time_secs();
                clock.observe_repaint();
                let beh = behavior();
                let happy_active = !reduced && t < clock.happy_until.get();
                let cheering_active = !reduced && t < clock.cheering_until.get();

                let mut p = Painter::new();
                for entry in &prepared {
                    let st = beh
                        .member_states
                        .get(entry.slot.member_idx)
                        .copied()
                        .unwrap_or_default();
                    let mood = if cheering_active {
                        AvatarMood::Cheering
                    } else if happy_active {
                        AvatarMood::Happy
                    } else {
                        st.mood
                    };
                    let explicit_gaze = beh
                        .shared_gaze
                        .map(|g| compute_group_member_gaze((g.x, g.y), entry.slot.slot_norm_x));

                    let (prev_state, progress) = if reduced {
                        (None, 1.0)
                    } else {
                        evaluate_blended_transition(&entry.transition_key, st.motion_state, t)
                    };
                    let curr_pose = compute_group_troupe_member_pose(
                        st.motion_state,
                        mood,
                        explicit_gaze,
                        entry.personality,
                        entry.member_seed,
                        t,
                        reduced,
                    );
                    let pose = if let Some(prev) = prev_state {
                        let prev_pose = compute_group_troupe_member_pose(
                            prev,
                            mood,
                            explicit_gaze,
                            entry.personality,
                            entry.member_seed,
                            t,
                            reduced,
                        );
                        blend_poses(&prev_pose, &curr_pose, progress)
                    } else {
                        curr_pose
                    };
                    let frame = project_frame(&entry.volume, &pose, entry.palette);
                    p = paint_avatar_frame_into(
                        p,
                        &frame,
                        entry.slot.x,
                        entry.slot.y,
                        entry.slot.size_px,
                        false,
                    );
                }
                p
            })
            .w(px(canvas_w))
            .h(px(height_px)),
        )
}

#[cfg(test)]
mod tests {
    use super::AvatarOrbitDrag;
    use vibex_ui::bot_avatar::AvatarPose;

    #[test]
    fn orbit_drag_rotates_and_springs_back_smoothly() {
        let mut orbit = AvatarOrbitDrag::default();
        assert!(!orbit.is_active());

        orbit.begin_drag(5.0, 2.0, 1.0);
        assert!(orbit.is_active());
        assert!(orbit.recently_dragged(1.0));

        // Dragging right (+100px) rotates yaw positively; dragging down (+110px) tilts to steep top-down pitch.
        orbit.update_drag(105.0, 112.0);
        assert!(
            orbit.yaw > 1.2,
            "expected substantial positive yaw, got {}",
            orbit.yaw
        );
        assert!(
            orbit.pitch <= -1.05 && orbit.pitch >= -1.48,
            "expected steep top-view downward pitch, got {}",
            orbit.pitch
        );

        let mut pose = AvatarPose::default();
        orbit.apply_to_pose(&mut pose);
        assert!(pose.yaw > 1.2);
        assert!(pose.scale_x > 1.03);

        // Spin past 360 degrees, release, verify shortest-path wrap and spring settle.
        orbit.update_drag(460.0, 42.0);
        orbit.end_drag(0.0, 0.0, 1.5);
        assert!(orbit.yaw.abs() <= std::f32::consts::PI + 1e-4);
        assert!(orbit.recently_dragged(1.6));
        assert!(!orbit.recently_dragged(1.8));

        let mut t = 1.5_f32;
        for _ in 0..90 {
            t += 0.033;
            orbit.step(t, false);
        }
        assert!(
            !orbit.is_active() && orbit.yaw.abs() < 1e-3 && orbit.pitch.abs() < 1e-3,
            "orbit should settle smoothly back to resting pose, got yaw={} pitch={}",
            orbit.yaw,
            orbit.pitch
        );
    }

    #[test]
    fn blended_transition_does_not_freeze_on_backward_clock_jump() {
        let key = "test:backward_clock_jump:cat";
        let _ = super::evaluate_blended_transition(key, super::AvatarMotionState::Thinking, 10.0);
        // Transition to Idle at t=10.1 starts a blend from Thinking -> Idle.
        let (prev, blend) =
            super::evaluate_blended_transition(key, super::AvatarMotionState::Idle, 10.1);
        assert_eq!(prev, Some(super::AvatarMotionState::Thinking));
        assert!(blend < 0.05);

        // If a clock jump moves `now_secs` behind `changed_at`, Idle must snap cleanly
        // instead of freezing indefinitely on Thinking at blend=0.0.
        let (prev_after_jump, blend_after_jump) =
            super::evaluate_blended_transition(key, super::AvatarMotionState::Idle, 2.0);
        assert_eq!(prev_after_jump, None);
        assert!((blend_after_jump - 1.0).abs() < 1e-6);
    }

    #[test]
    fn distinct_surface_keys_do_not_clobber_each_other() {
        let sidebar_key = "c1:0:1106247680:bot_a:cat";
        let main_key = "c2:1:1110441984:bot_a:cat";

        let _ =
            super::evaluate_blended_transition(sidebar_key, super::AvatarMotionState::Idle, 5.0);
        let _ =
            super::evaluate_blended_transition(main_key, super::AvatarMotionState::Thinking, 12.0);

        let (sidebar_prev, sidebar_blend) =
            super::evaluate_blended_transition(sidebar_key, super::AvatarMotionState::Idle, 5.033);
        assert_eq!(sidebar_prev, None);
        assert!((sidebar_blend - 1.0).abs() < 1e-6);
    }

    #[test]
    fn evaluate_blended_transition_retains_inflight_crossfades_past_capacity() {
        let mut map = std::collections::HashMap::new();
        let active_key = "avatar:inflight";

        assert_eq!(
            super::evaluate_blended_transition_in(
                &mut map,
                active_key,
                super::AvatarMotionState::Idle,
                10.0,
            ),
            (None, 1.0)
        );
        let (prev, progress) = super::evaluate_blended_transition_in(
            &mut map,
            active_key,
            super::AvatarMotionState::Working,
            10.0,
        );
        assert_eq!(prev, Some(super::AvatarMotionState::Idle));
        assert!(progress.abs() < 1e-5);

        // Flood more than MAX_TRANSITION_ENTRIES settled/idle avatar keys while
        // `active_key` is still mid-crossfade.
        for i in 0..(super::MAX_TRANSITION_ENTRIES + 24) {
            let idle_key = format!("avatar:idle:{i}");
            assert_eq!(
                super::evaluate_blended_transition_in(
                    &mut map,
                    &idle_key,
                    super::AvatarMotionState::Idle,
                    10.10,
                ),
                (None, 1.0)
            );
            assert!(
                map.len() <= super::MAX_TRANSITION_ENTRIES,
                "transition map exceeded cap: {}",
                map.len()
            );
        }

        // The in-flight crossfade must survive intact and report smooth progress.
        let (prev_mid, progress_mid) = super::evaluate_blended_transition_in(
            &mut map,
            active_key,
            super::AvatarMotionState::Working,
            10.17,
        );
        assert_eq!(prev_mid, Some(super::AvatarMotionState::Idle));
        assert!(
            (progress_mid - 0.5).abs() < 0.02,
            "expected ~0.5 mid-blend progress, got {progress_mid}"
        );
    }

    #[test]
    fn evaluate_blended_transition_evicts_only_oldest_when_all_entries_are_active() {
        let mut map = std::collections::HashMap::new();
        let base_t = 20.0_f32;

        // Fill all 64 slots with simultaneous in-flight crossfades at strictly
        // increasing timestamps (0 is oldest, 63 is newest).
        for i in 0..super::MAX_TRANSITION_ENTRIES {
            let key = format!("avatar:active:{i:02}");
            let start_t = base_t + (i as f32) * 0.002;
            let _ = super::evaluate_blended_transition_in(
                &mut map,
                &key,
                super::AvatarMotionState::Thinking,
                start_t - 0.5,
            );
            let (prev, _) = super::evaluate_blended_transition_in(
                &mut map,
                &key,
                super::AvatarMotionState::Working,
                start_t,
            );
            assert_eq!(prev, Some(super::AvatarMotionState::Thinking));
        }
        assert_eq!(map.len(), super::MAX_TRANSITION_ENTRIES);

        // Insert one more key while all 64 are still within TRANSITION_BLEND_DURATION.
        let insert_t = base_t + 0.20;
        let _ = super::evaluate_blended_transition_in(
            &mut map,
            "avatar:overflow",
            super::AvatarMotionState::Idle,
            insert_t,
        );
        assert_eq!(map.len(), super::MAX_TRANSITION_ENTRIES);
        assert!(
            !map.contains_key("avatar:active:00"),
            "oldest active crossfade must be evicted first"
        );
        assert!(map.contains_key("avatar:overflow"));
        for i in 1..super::MAX_TRANSITION_ENTRIES {
            let key = format!("avatar:active:{i:02}");
            assert!(
                map.contains_key(&key),
                "newer active crossfade {key} must be retained"
            );
            let (prev, progress) = super::evaluate_blended_transition_in(
                &mut map,
                &key,
                super::AvatarMotionState::Working,
                insert_t,
            );
            assert_eq!(prev, Some(super::AvatarMotionState::Thinking));
            assert!(progress > 0.0 && progress < 1.0);
        }
    }

    #[test]
    fn with_orbit_state_stays_bounded_and_preserves_active_orbits() {
        let mut map = std::collections::HashMap::new();

        // Start one active orbit drag, then insert >64 inactive keys.
        super::with_orbit_state_in(&mut map, "orbit:dragged", |orbit| {
            orbit.begin_drag(0.0, 0.0, 1.0);
            orbit.update_drag(40.0, 0.0);
        });
        for i in 0..(super::MAX_ORBIT_ENTRIES + 20) {
            let key = format!("orbit:inactive:{i}");
            let active = super::with_orbit_state_in(&mut map, &key, |orbit| orbit.is_active());
            assert!(!active);
            assert!(map.len() <= super::MAX_ORBIT_ENTRIES);
        }
        let still_dragging =
            super::with_orbit_state_in(&mut map, "orbit:dragged", |orbit| orbit.dragging);
        assert!(still_dragging, "active orbit must survive inactive churn");

        // Now fill >64 actively dragging orbits and ensure capacity stays strictly capped at 64.
        for i in 0..(super::MAX_ORBIT_ENTRIES + 16) {
            let key = format!("orbit:active:{i:02}");
            super::with_orbit_state_in(&mut map, &key, |orbit| {
                orbit.begin_drag(0.0, 0.0, 2.0 + i as f32 * 0.01);
                orbit.update_drag(25.0, 10.0);
            });
            assert!(
                map.len() <= super::MAX_ORBIT_ENTRIES,
                "orbit map exceeded cap: {}",
                map.len()
            );
        }
        assert_eq!(map.len(), super::MAX_ORBIT_ENTRIES);
        // Existing-key hit preserves its state without evicting.
        let latest_key = format!("orbit:active:{:02}", super::MAX_ORBIT_ENTRIES + 15);
        let latest_yaw = super::with_orbit_state_in(&mut map, &latest_key, |orbit| orbit.yaw);
        assert!(latest_yaw > 0.0);
        assert_eq!(map.len(), super::MAX_ORBIT_ENTRIES);

        // Also exercise the global `with_orbit_state` wrapper past 64 entries.
        for i in 0..(super::MAX_ORBIT_ENTRIES + 10) {
            let key = format!("test:global_orbit_bound:{i}");
            let _ = super::with_orbit_state(&key, |orbit| orbit.is_active());
        }
        let global_len = super::orbit_store()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len();
        assert!(
            global_len <= super::MAX_ORBIT_ENTRIES,
            "global orbit store exceeded cap: {global_len}"
        );
    }

    #[test]
    fn bot_avatar_circle_and_group_avatar_render_synchronously_without_deferred_images() {
        use std::sync::Arc;

        use nsh_core::{
            AttributedText, Core, MountItem, Points, Size, TextEngine, TextLayout, ViewKind,
            element::{IntoElement, Root, component},
            prelude::*,
        };
        use vibex_core::{BotAvatar, BotAvatarColor, BotAvatarKind, BotExpressionState};

        #[derive(Default)]
        struct NoopTextEngine;

        impl TextEngine for NoopTextEngine {
            type Prepared = usize;
            fn prepare(&self, text: &AttributedText) -> usize {
                text.text.chars().count()
            }
            fn measure(&self, &chars: &usize, _: Option<Points>) -> Size<Points> {
                Size {
                    width: Points(chars as f32 * 8.0),
                    height: Points(16.0),
                }
            }
            fn layout(&self, _: &usize, _: Size<Points>) -> TextLayout {
                TextLayout(Arc::new(()))
            }
        }

        #[component]
        fn AvatarSyncTestRoot() -> impl IntoElement {
            let vol_a = BotAvatar::default();
            let vol_b = BotAvatar {
                tile_color: BotAvatarColor::Indigo,
                ..BotAvatar::default()
            };
            let emoji_av = BotAvatar {
                kind: BotAvatarKind::Emoji {
                    emoji: "🤖".to_string(),
                },
                tile_color: BotAvatarColor::Amber,
                ..BotAvatar::default()
            };
            view()
                .child(super::bot_avatar_circle(
                    &vol_a,
                    BotExpressionState::Idle,
                    30.0,
                    true,
                    false,
                ))
                .child(super::bot_avatar_circle(
                    &emoji_av,
                    BotExpressionState::Working,
                    30.0,
                    true,
                    true,
                ))
                .child(super::bot_group_avatar(
                    &[
                        (vol_a, BotExpressionState::Idle),
                        (vol_b, BotExpressionState::Working),
                    ],
                    30.0,
                    rgb(0x111827).into(),
                    true,
                ))
        }

        let mut core = Core::new(
            NoopTextEngine,
            Size {
                width: Points(200.0),
                height: Points(200.0),
            },
        );
        let root = Root::new::<AvatarSyncTestRoot>(|| ());
        core.mount_root(&root);

        let mut canvas_count = 0usize;
        let mut image_count = 0usize;
        for _ in 0..4 {
            let Some(batch) = core.commit() else {
                break;
            };
            for item in batch.items {
                if let MountItem::Create { kind, .. } = item {
                    match kind {
                        ViewKind::Canvas => canvas_count += 1,
                        ViewKind::Image => image_count += 1,
                        _ => {}
                    }
                }
            }
        }

        assert!(
            canvas_count >= 2,
            "expected synchronous Canvas nodes for static volumetric & group avatars, got {canvas_count}"
        );
        assert_eq!(
            image_count, 0,
            "static Bot & Group avatars must not mount deferred ViewKind::Image SVGs"
        );
    }

    #[test]
    fn group_troupe_ordering_centers_lead_bot_for_three_or_more_members() {
        assert_eq!(
            super::order_group_troupe_indices(0, None),
            Vec::<usize>::new()
        );
        assert_eq!(super::order_group_troupe_indices(1, Some(0)), vec![0]);
        assert_eq!(super::order_group_troupe_indices(2, Some(0)), vec![0, 1]);
        assert_eq!(super::order_group_troupe_indices(3, Some(0)), vec![1, 0, 2]);
        assert_eq!(super::order_group_troupe_indices(3, Some(1)), vec![0, 1, 2]);
        assert_eq!(super::order_group_troupe_indices(3, Some(2)), vec![0, 2, 1]);
        assert_eq!(super::order_group_troupe_indices(5, Some(4)), vec![0, 4, 1]);
    }

    #[test]
    fn group_troupe_layout_aligns_bases_horizontally_with_non_overlapping_spacing() {
        let (canvas_w, slots) = super::compute_group_troupe_layout(3, 66.0);
        assert!(canvas_w > 130.0);
        assert_eq!(slots.len(), 3);

        // Paint order: left and right teammates first, front-center hero last.
        let left = slots.iter().find(|s| s.member_idx == 0).unwrap();
        let center = slots.iter().find(|s| s.member_idx == 1).unwrap();
        let right = slots.iter().find(|s| s.member_idx == 2).unwrap();
        assert!(slots[2].is_front && slots[2].member_idx == 1);
        assert!(center.size_px > left.size_px);
        assert!((left.size_px - right.size_px).abs() < 1e-3);

        // Strictly left-to-right horizontal row with airy non-overlapping visible bodies.
        let left_cx = left.x + left.size_px * 0.5;
        let center_cx = center.x + center.size_px * 0.5;
        let right_cx = right.x + right.size_px * 0.5;
        assert!(left_cx < center_cx && center_cx < right_cx);
        let min_visible_clear_step = 0.305 * center.size_px + 0.305 * left.size_px;
        assert!(
            (center_cx - left_cx) > min_visible_clear_step + 4.0,
            "side and center visible bodies should have clean breathing room"
        );

        // Visible bottoms align evenly along the top of the group-name pill.
        let left_bottom = left.y + 0.802 * left.size_px;
        let center_bottom = center.y + 0.802 * center.size_px;
        let right_bottom = right.y + 0.802 * right.size_px;
        assert!((left_bottom - center_bottom).abs() < 1.0);
        assert!((right_bottom - center_bottom).abs() < 1.0);
    }

    #[test]
    fn group_troupe_animates_independently_at_rest_and_converges_on_explicit_gaze() {
        // At rest (no explicit gaze), teammates animate independently rather than locking eyes.
        let pose_a = super::compute_group_troupe_member_pose(
            super::AvatarMotionState::Idle,
            super::AvatarMood::Neutral,
            None,
            super::BotIdlePersonality::GentleRoll,
            101,
            2.4,
            false,
        );
        let pose_b = super::compute_group_troupe_member_pose(
            super::AvatarMotionState::Idle,
            super::AvatarMood::Neutral,
            None,
            super::BotIdlePersonality::CuriousTilt,
            202,
            2.4,
            false,
        );
        assert_ne!(pose_a, pose_b);

        // With an explicit shared gaze (typing/hover), horizontal parallax converges gently.
        let left_gaze = super::compute_group_member_gaze((0.0, 0.48), -0.48);
        let center_gaze = super::compute_group_member_gaze((0.0, 0.48), 0.0);
        let right_gaze = super::compute_group_member_gaze((0.0, 0.48), 0.48);
        assert!(left_gaze.x > 0.10);
        assert!(center_gaze.x.abs() < 1e-4);
        assert!(right_gaze.x < -0.10);
        assert!((left_gaze.y - 0.48).abs() < 1e-4);

        // Reduced motion keeps a stable static pose across timestamps.
        let p1 = super::compute_group_troupe_member_pose(
            super::AvatarMotionState::Idle,
            super::AvatarMood::Neutral,
            None,
            super::BotIdlePersonality::Default,
            7,
            0.5,
            true,
        );
        let p2 = super::compute_group_troupe_member_pose(
            super::AvatarMotionState::Idle,
            super::AvatarMood::Neutral,
            None,
            super::BotIdlePersonality::Default,
            7,
            9.5,
            true,
        );
        assert_eq!(p1, p2);
    }

    #[test]
    fn peer_bot_avatar_resolves_deterministic_3d_silhouette_and_color() {
        use vibex_core::{BotAvatarColor, BotAvatarKind, BotId, DiscoverablePeerBotSummary};

        let explicit = DiscoverablePeerBotSummary {
            bot_id: BotId::parse("bot_remote_clover").unwrap(),
            slug: "clover".into(),
            name: "四叶".into(),
            description: String::new(),
            avatar: None,
            avatar_id: Some("preset-orb".into()),
            avatar_color: Some("#10B981".into()),
            paused: false,
            autonomy_preset: Default::default(),
            execution_policy: Default::default(),
        };
        let resolved =
            super::resolve_peer_bot_avatar("peer:box:bot_remote_clover", Some(&explicit));
        assert_eq!(resolved.tile_color, BotAvatarColor::Emerald);
        assert!(matches!(
            resolved.kind,
            BotAvatarKind::Silhouette { ref spec } if spec.id == "preset-orb"
        ));

        let fallback_a = super::resolve_peer_bot_avatar("peer:box:bot_unknown", None);
        let fallback_b = super::resolve_peer_bot_avatar("peer:box:bot_unknown", None);
        assert_eq!(fallback_a, fallback_b);
        assert!(matches!(fallback_a.kind, BotAvatarKind::Silhouette { .. }));
    }

    #[test]
    fn orbit_and_transition_stores_recover_from_poisoned_mutexes() {
        let orbit_mutex = std::sync::Mutex::new(std::collections::HashMap::new());
        super::with_orbit_state_in_mutex(&orbit_mutex, "bot:poison", |orbit| {
            orbit.begin_drag(0.0, 0.0, 1.0);
            orbit.update_drag(32.0, 0.0);
        });
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = orbit_mutex.lock().unwrap();
            panic!("poison orbit store");
        }));
        assert!(orbit_mutex.is_poisoned());

        let (dragging, yaw) =
            super::with_orbit_state_in_mutex(&orbit_mutex, "bot:poison", |orbit| {
                (orbit.dragging, orbit.yaw)
            });
        assert!(dragging, "persisted drag state must survive mutex poison");
        assert!(yaw.abs() > 0.0);

        let transition_mutex = std::sync::Mutex::new(std::collections::HashMap::new());
        let initial = super::evaluate_blended_transition_in_mutex(
            &transition_mutex,
            "bot:poison",
            super::AvatarMotionState::Idle,
            1.0,
        );
        assert_eq!(initial, (None, 1.0));
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = transition_mutex.lock().unwrap();
            panic!("poison transition store");
        }));
        assert!(transition_mutex.is_poisoned());

        let (prev, blend) = super::evaluate_blended_transition_in_mutex(
            &transition_mutex,
            "bot:poison",
            super::AvatarMotionState::Thinking,
            1.5,
        );
        assert_eq!(prev, Some(super::AvatarMotionState::Idle));
        assert!(blend < 1.0);
    }

    #[test]
    fn avatar_live_clock_remains_copy() {
        fn assert_copy<T: Copy>() {}
        assert_copy::<super::AvatarLiveClock>();
    }

    #[test]
    fn avatar_clock_demand_parks_after_four_idle_ticks_and_wakes_immediately() {
        let (demand, mut wake_rx) = super::AvatarClockDemand::new();
        let mut idle_ticks = 0_u8;

        // First 3 idle ticks stay within the grace window and do not park.
        for expected in 1..super::AVATAR_CLOCK_IDLE_PARK_TICKS {
            assert!(
                !demand.record_tick_and_try_park(false, &mut idle_ticks),
                "should not park on idle tick {expected}"
            );
            assert_eq!(idle_ticks, expected);
            assert!(!demand.parked.load(super::Ordering::Acquire));
        }

        // An active reaction window or a fresh demand resets the grace counter.
        assert!(!demand.record_tick_and_try_park(true, &mut idle_ticks));
        assert_eq!(idle_ticks, 0);

        demand.request_tick();
        assert!(
            wake_rx.try_recv().is_err(),
            "request_tick while unparked should not enqueue spurious wake signals"
        );
        assert!(!demand.record_tick_and_try_park(false, &mut idle_ticks));
        assert_eq!(idle_ticks, 0);

        // 4 consecutive idle ticks transition cleanly into parked 0 Hz state.
        for _ in 0..(super::AVATAR_CLOCK_IDLE_PARK_TICKS - 1) {
            assert!(!demand.record_tick_and_try_park(false, &mut idle_ticks));
        }
        assert!(demand.record_tick_and_try_park(false, &mut idle_ticks));
        assert!(demand.parked.load(super::Ordering::Acquire));
        assert!(wake_rx.try_recv().is_err());

        // Waking from parked enqueues a wake notification and keeps demand latched.
        demand.request_tick();
        assert!(
            wake_rx.try_recv().is_ok(),
            "request_tick while parked must wake the receiver immediately"
        );
        demand.exit_park();
        idle_ticks = 0;
        assert!(!demand.parked.load(super::Ordering::Acquire));
        assert!(
            !demand.record_tick_and_try_park(false, &mut idle_ticks),
            "latched demand must keep the first tick after wake active"
        );
        assert_eq!(idle_ticks, 0);
    }

    #[test]
    fn avatar_clock_demand_handles_concurrent_request_tick_without_lost_wakeups() {
        use std::sync::{Arc, Barrier};

        let (demand, mut wake_rx) = super::AvatarClockDemand::new();
        for _ in 0..200 {
            demand.demanded.store(false, super::Ordering::SeqCst);
            demand.parked.store(false, super::Ordering::SeqCst);
            while wake_rx.try_recv().is_ok() {}

            let barrier = Arc::new(Barrier::new(2));
            let d_worker = Arc::clone(&demand);
            let b_worker = Arc::clone(&barrier);
            let handle = std::thread::spawn(move || {
                b_worker.wait();
                d_worker.request_tick();
            });

            barrier.wait();
            let mut idle_ticks = super::AVATAR_CLOCK_IDLE_PARK_TICKS - 1;
            let entered_park = demand.record_tick_and_try_park(false, &mut idle_ticks);
            handle.join().unwrap();

            if entered_park {
                // If the ticker committed to parking while `request_tick` raced,
                // a wakeup MUST be delivered on `wake_rx`.
                assert!(
                    wake_rx.try_recv().is_ok(),
                    "concurrent request_tick must never lose a wakeup when entering park"
                );
                demand.exit_park();
            } else {
                assert!(!demand.parked.load(super::Ordering::Acquire));
            }
        }
    }

    #[test]
    fn avatar_clock_demand_dropping_senders_terminates_wake_rx() {
        let (demand, mut wake_rx) = super::AvatarClockDemand::new();
        let weak = std::sync::Arc::downgrade(&demand);
        let mut idle_ticks = super::AVATAR_CLOCK_IDLE_PARK_TICKS - 1;
        assert!(demand.record_tick_and_try_park(false, &mut idle_ticks));

        // Dropping the last strong Arc drops `wake_tx`, closing `wake_rx` cleanly.
        drop(demand);
        assert!(weak.upgrade().is_none());
        let closed = futures_util::future::FutureExt::now_or_never(futures_util::StreamExt::next(
            &mut wake_rx,
        ));
        assert_eq!(closed, Some(None));
    }
}
