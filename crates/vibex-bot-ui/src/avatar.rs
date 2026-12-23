//! Procedural volumetric Bot avatars rendered via Native Shell (`nsh`) Canvas
//! for live animated focal views and standalone SVG for compact badges & groups.

use std::{
    collections::HashMap,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use futures_util::StreamExt as _;
use nsh_core::{
    canvas::{CanvasGradient, FillRule, LineCap, LineJoin},
    element::{ClaimRequest, PointerEvents, ResponderEvent, TouchClaim},
    prelude::*,
};
use vibex_core::{BotAvatar, BotAvatarColor, BotAvatarKind, BotExpressionState};
use vibex_ui::bot_avatar::{
    AvatarFrame, AvatarMood, AvatarMotionState, AvatarPose, AvatarRenderPalette, AvatarRgba,
    BotIdlePersonality, CHEER_REACTION_COUNT, DEFAULT_AVATAR_DEPTH, GazeTarget, ProjectedEye,
    ProjectedRibbon, SliceFillRule, blend_poses, compute_pose_with_personality,
    compute_static_pose, gallery_presets, get_or_build_volume, hash_seed, project_frame,
    render_bot_avatar_svg, resolve_bot_silhouette,
};

use crate::theme::{bot_palette, with_alpha};

static NEXT_AVATAR_CLOCK_ID: AtomicU64 = AtomicU64::new(1);

/// Shared lightweight 30fps animation clock owned by an NSH root so focal
/// volumetric avatars animate smoothly without resetting across snapshot pushes.
#[derive(Clone, Copy)]
pub struct AvatarLiveClock {
    clock_id: u64,
    time_secs: Signal<f32>,
    happy_until: Signal<f32>,
    cheering_started_at: Signal<f32>,
    cheering_until: Signal<f32>,
    cheering_seed: Signal<u32>,
    orbit_bump: Signal<u64>,
}

impl AvatarLiveClock {
    /// Current animation clock timestamp in seconds (subscribes caller to 30fps ticks).
    pub fn time_secs(&self) -> f32 {
        self.time_secs.get()
    }

    /// Reads current animation timestamp without subscribing the caller.
    pub fn peek_time_secs(&self) -> f32 {
        self.time_secs.with_untracked(|v| *v)
    }

    /// Forces subscribed live avatar canvases to repaint immediately (e.g. during
    /// interactive 3D drag even between timer ticks or under reduced motion).
    pub fn trigger_repaint(&self) {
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
    }
}

/// Spawns a single background 30fps animation ticker scoped to the calling NSH
/// component (automatically cancelled on unmount, pauses under reduced motion
/// or when the host marks Bot animations paused).
pub fn use_avatar_clock() -> AvatarLiveClock {
    let time_secs = signal(0.0_f32);
    let happy_until = signal(0.0_f32);
    let cheering_started_at = signal(0.0_f32);
    let cheering_until = signal(0.0_f32);
    let cheering_seed = signal(0_u32);
    let orbit_bump = signal(0_u64);
    let bridge =
        engine_context::<std::sync::Arc<crate::bridge::BotSpaceBridge>>().map(|ctx| (*ctx).clone());
    let mut pause_rx = bridge
        .as_ref()
        .map(|bridge| bridge.subscribe_animation_pause());

    spawn(async move {
        let mut elapsed = 0.0_f32;
        loop {
            let bridge_paused = bridge
                .as_ref()
                .is_some_and(|bridge| bridge.animations_paused() || bridge.reduced_motion());
            if bridge_paused {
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
            if !still_paused {
                elapsed += 0.033;
                time_secs.set(elapsed);
            }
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

pub(crate) fn with_orbit_state<R>(key: &str, f: impl FnOnce(&mut AvatarOrbitDrag) -> R) -> R {
    let Ok(mut map) = orbit_store().lock() else {
        let mut fallback = AvatarOrbitDrag::default();
        return f(&mut fallback);
    };
    if map.len() > 64 {
        map.retain(|_, v| v.is_active());
    }
    let entry = map.entry(key.to_string()).or_default();
    f(entry)
}

fn evaluate_blended_transition(
    key: &str,
    target: AvatarMotionState,
    now_secs: f32,
) -> (Option<AvatarMotionState>, f32) {
    const BLEND_DURATION: f32 = 0.34;
    let Ok(mut map) = transition_store().lock() else {
        return (None, 1.0);
    };
    if map.len() > 64 {
        map.clear();
    }
    let entry = map.entry(key.to_string()).or_insert(LiveTransition {
        prev: target,
        curr: target,
        changed_at: now_secs - BLEND_DURATION,
    });
    if entry.curr != target {
        entry.prev = entry.curr;
        entry.curr = target;
        entry.changed_at = now_secs;
    } else if now_secs < entry.changed_at {
        // Guard against any clock reset or backward timestamp jump freezing a
        // previous motion state (such as `Thinking` dots) indefinitely at t=0.
        entry.prev = target;
        entry.changed_at = now_secs - BLEND_DURATION;
    }
    let dt = (now_secs - entry.changed_at).max(0.0);
    if entry.prev != entry.curr && dt < BLEND_DURATION {
        (Some(entry.prev), (dt / BLEND_DURATION).clamp(0.0, 1.0))
    } else {
        (None, 1.0)
    }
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
    paint_avatar_frame_with_outline_into(p, frame, x, y, size_px, include_badge, None)
}

/// Paints a projected [`AvatarFrame`] into an existing [`Painter`] at `(x, y)`
/// scaled to `size_px × size_px`, optionally surrounded by a shape-hugging
/// cutout outline for overlapping group avatar clusters.
fn paint_avatar_frame_with_outline_into(
    p: Painter,
    frame: &AvatarFrame,
    x: f32,
    y: f32,
    size_px: f32,
    include_badge: bool,
    outline: Option<(Hsla, f32)>,
) -> Painter {
    let (pad, span) = match outline {
        Some((_, w)) if w > 0.1 => {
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
                        let t = clock.time_secs.get();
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
            let t = clock.time_secs.get();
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
                let t = clock.time_secs.get();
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
}
