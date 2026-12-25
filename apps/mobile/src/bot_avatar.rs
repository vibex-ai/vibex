//! Live volumetric Bot avatar renderer for the native mobile client.
//!
//! Draws the same procedural 3D volumetric silhouette, radial shading, eyes,
//! catchlights, ribbons, expression cross-fades, and interactive 3D touch-orbit
//! physics as the desktop Bot workspace directly onto Native Shell (`nsh`)
//! `canvas`, adapting dynamically to light and dark appearance.

use std::{
    cell::Cell,
    collections::HashMap,
    rc::Rc,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use nsh_core::{
    canvas::{CanvasGradient, FillRule, LineCap, LineJoin},
    element::{ClaimRequest, ImageSrc, PointerEvents, ResponderEvent, TouchClaim},
    prelude::*,
};
use vibex_core::{BotAvatar, BotAvatarKind, BotExpressionState};
use vibex_ui::bot_avatar::{
    AvatarFrame, AvatarMood, AvatarMotionState, AvatarPose, AvatarRenderPalette, AvatarRgba,
    BotIdlePersonality, DEFAULT_AVATAR_DEPTH, ProjectedEye, ProjectedRibbon, SliceFillRule,
    blend_poses, compute_pose_with_personality, compute_static_pose, gallery_presets,
    get_or_build_volume, hash_seed, project_frame, render_bot_avatar_svg, resolve_bot_silhouette,
};

static NEXT_MOBILE_AVATAR_CLOCK_ID: AtomicU64 = AtomicU64::new(1);

/// Minimum touch drag distance (points) before a press upgrades into 3D orbit.
const AVATAR_DRAG_SLOP_PX: f32 = 4.5;

/// Shared lightweight 30fps animation clock for mobile volumetric Bot avatars.
///
/// Lazily spawns its background timer when the first live avatar renders, and
/// idles at low frequency when no Bots are present or reduced motion is active.
#[derive(Clone)]
pub(crate) struct MobileAvatarClock {
    clock_id: u64,
    time_secs: Signal<f32>,
    happy_until: Signal<f32>,
    orbit_bump: Signal<u64>,
    active: Signal<bool>,
    alive: Rc<Cell<bool>>,
    started: Rc<Cell<bool>>,
}

impl MobileAvatarClock {
    pub(crate) fn new(alive: Rc<Cell<bool>>) -> Self {
        Self {
            clock_id: NEXT_MOBILE_AVATAR_CLOCK_ID.fetch_add(1, Ordering::Relaxed),
            time_secs: signal(0.0_f32),
            happy_until: signal(0.0_f32),
            orbit_bump: signal(0_u64),
            active: signal(false),
            alive,
            started: Rc::new(Cell::new(false)),
        }
    }

    pub(crate) fn set_active(&self, active: bool) {
        if self.active.get_untracked() != active {
            self.active.set(active);
        }
    }

    pub(crate) fn ensure_started(&self) {
        if self.started.replace(true) {
            return;
        }
        let time_secs = self.time_secs;
        let active = self.active;
        let alive = self.alive.clone();
        crate::session::detach(async move {
            let mut elapsed = 0.0_f32;
            loop {
                if !alive.get() {
                    break;
                }
                if !active.get_untracked() || reduce_motion() {
                    timer(Duration::from_millis(300)).await;
                    continue;
                }
                timer(Duration::from_millis(33)).await;
                if !alive.get() {
                    break;
                }
                if active.get_untracked() && !reduce_motion() {
                    elapsed += 0.033;
                    time_secs.set(elapsed);
                }
            }
        });
    }

    fn peek_time_secs(&self) -> f32 {
        self.time_secs.with_untracked(|v| *v)
    }

    fn trigger_repaint(&self) {
        let next = self.orbit_bump.with_untracked(|v| v.wrapping_add(1));
        self.orbit_bump.set(next);
    }

    fn observe_repaint(&self) {
        let _ = self.orbit_bump.get();
    }

    fn trigger_happy(&self) {
        let now = self.peek_time_secs();
        self.happy_until.set(now + 1.15);
        self.trigger_repaint();
    }
}

/// Interactive 3D touch-and-drag perspective controller with spring-back inertia.
#[derive(Debug, Clone, Copy)]
struct AvatarOrbitDrag {
    dragging: bool,
    yaw: f32,
    pitch: f32,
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

    #[inline]
    fn is_active(&self) -> bool {
        self.dragging
            || self.yaw.abs() > 0.0015
            || self.pitch.abs() > 0.0015
            || self.vel_yaw.abs() > 0.005
            || self.vel_pitch.abs() > 0.005
    }

    #[inline]
    fn recently_dragged(&self, now_secs: f32) -> bool {
        self.dragging || (now_secs - self.last_drag_end) < 0.22
    }

    fn begin_drag(&mut self, initial_dx: f32, initial_dy: f32, now_secs: f32) {
        self.dragging = true;
        self.start_yaw = self.yaw;
        self.start_pitch = self.pitch;
        self.grab_dx = initial_dx;
        self.grab_dy = initial_dy;
        self.vel_yaw = 0.0;
        self.vel_pitch = 0.0;
        self.last_step_time = now_secs;
    }

    fn update_drag(&mut self, dx: f32, dy: f32) {
        if !self.dragging {
            return;
        }
        let rel_x = dx - self.grab_dx;
        let rel_y = dy - self.grab_dy;
        self.yaw = self.start_yaw + rel_x * Self::YAW_PER_PX;
        self.pitch = (self.start_pitch - rel_y * Self::PITCH_PER_PX)
            .clamp(-Self::MAX_PITCH, Self::MAX_PITCH);
    }

    fn end_drag(&mut self, vx: f32, vy: f32, now_secs: f32) {
        if !self.dragging {
            return;
        }
        self.dragging = false;
        self.last_drag_end = now_secs;
        self.last_step_time = now_secs;
        let pi = std::f32::consts::PI;
        self.yaw = (self.yaw + pi).rem_euclid(std::f32::consts::TAU) - pi;
        self.vel_yaw = (vx * 0.0045).clamp(-6.5, 6.5);
        self.vel_pitch = (-vy * 0.0038).clamp(-4.5, 4.5);
    }

    fn step(&mut self, now_secs: f32, reduced_motion: bool) {
        let dt = if self.last_step_time < 0.0 {
            0.0
        } else {
            (now_secs - self.last_step_time).clamp(0.0, 0.08)
        };
        self.last_step_time = now_secs;

        if self.dragging {
            return;
        }
        if !self.is_active() || reduced_motion {
            self.yaw = 0.0;
            self.pitch = 0.0;
            self.vel_yaw = 0.0;
            self.vel_pitch = 0.0;
            return;
        }
        if dt <= 0.0 {
            return;
        }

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

    fn apply_to_pose(&self, pose: &mut AvatarPose) {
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

fn with_orbit_state<R>(key: &str, f: impl FnOnce(&mut AvatarOrbitDrag) -> R) -> R {
    let mut map = orbit_store()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    with_orbit_state_in(&mut map, key, f)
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

fn evaluate_blended_transition(
    key: &str,
    target: AvatarMotionState,
    now_secs: f32,
) -> (Option<AvatarMotionState>, f32) {
    let mut map = transition_store()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    evaluate_blended_transition_in(&mut map, key, target, now_secs)
}

fn claim_avatar_orbit_drag(req: &ClaimRequest) {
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

fn resolve_idle_personality(silhouette_id: &str) -> BotIdlePersonality {
    gallery_presets()
        .into_iter()
        .find(|p| p.spec.id == silhouette_id)
        .map(|p| p.personality)
        .unwrap_or_default()
}

#[inline]
fn avatar_rgba_to_hsla(c: AvatarRgba) -> Hsla {
    let a = (c.a.clamp(0.0, 1.0) * 255.0).round() as u32;
    let packed = ((c.r as u32) << 24) | ((c.g as u32) << 16) | ((c.b as u32) << 8) | a;
    rgba(packed).into()
}

fn paint_avatar_frame(frame: &AvatarFrame, size_px: f32) -> Painter {
    let scale = (size_px / 100.0).max(0.1);
    let mut p = Painter::new().save().scale(scale, scale);

    for ribbon in &frame.back_ribbons {
        p = paint_ribbon(p, ribbon);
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

/// Renders a crisp static 3D volumetric Bot avatar on Native Shell `canvas`
/// without spawning an animation timer, adapting dynamically to light and dark
/// appearance with pointer events disabled for enclosing buttons.
pub(crate) fn render_mobile_bot_avatar_static(
    avatar: &BotAvatar,
    expression: BotExpressionState,
    size_px: f32,
) -> AnyElement {
    let root = view()
        .relative()
        .size(px(size_px))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .pointer_events(PointerEvents::None);

    if matches!(avatar.kind, BotAvatarKind::Emoji { .. }) {
        let avatar_clone = avatar.clone();
        return root
            .child(dynamic(move || {
                let svg_markup = render_bot_avatar_svg(&avatar_clone, expression, dark(), 96);
                image(ImageSrc::svg_markup(&svg_markup))
                    .size(px(size_px))
                    .into_element()
            }))
            .into_element();
    }

    let spec = resolve_bot_silhouette(avatar);
    let volume = get_or_build_volume(&spec, DEFAULT_AVATAR_DEPTH);
    let tile_color = avatar.tile_color;
    let pose = compute_static_pose(
        AvatarMotionState::from(expression),
        AvatarMood::Neutral,
        None,
    );

    root.child(
        canvas(move || {
            let palette = AvatarRenderPalette::from_bot_color(tile_color, dark());
            let frame = project_frame(&volume, &pose, palette);
            paint_avatar_frame(&frame, size_px)
        })
        .size(px(size_px)),
    )
    .into_element()
}

/// Renders a live 30fps animated volumetric Bot avatar on Native Shell `canvas`.
///
/// When `interactive` is `true`, dragging spins the avatar in 3D with tactile
/// spring-back inertia and tapping triggers a joyful jump reaction. When
/// `interactive` is `false`, pointer events pass through to enclosing buttons.
pub(crate) fn render_mobile_bot_avatar(
    seed_key: &str,
    avatar: &BotAvatar,
    expression: BotExpressionState,
    size_px: f32,
    interactive: bool,
    clock: MobileAvatarClock,
) -> AnyElement {
    clock.ensure_started();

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
        let avatar_clone = avatar.clone();
        return root
            .child(dynamic(move || {
                let svg_markup = render_bot_avatar_svg(&avatar_clone, expression, dark(), 96);
                image(ImageSrc::svg_markup(&svg_markup))
                    .size(px(size_px))
                    .into_element()
            }))
            .into_element();
    }

    let spec = resolve_bot_silhouette(avatar);
    let personality = resolve_idle_personality(&spec.id);
    let volume = get_or_build_volume(&spec, DEFAULT_AVATAR_DEPTH);
    let tile_color = avatar.tile_color;
    let target_state = AvatarMotionState::from(expression);
    let seed = hash_seed(seed_key);
    let transition_key = format!(
        "m{}:{}:{}:{seed_key}:{}",
        clock.clock_id,
        interactive as u8,
        size_px.to_bits(),
        spec.id
    );
    let orbit_key = format!("mlive:c{}:{seed_key}:{}", clock.clock_id, spec.id);

    if interactive {
        let press_key = orbit_key.clone();
        let grant_key = orbit_key.clone();
        let move_key = orbit_key.clone();
        let release_key = orbit_key.clone();
        let terminate_key = orbit_key.clone();
        let grant_clock = clock.clone();
        let move_clock = clock.clone();
        let release_clock = clock.clone();
        let terminate_clock = clock.clone();
        let press_clock = clock.clone();

        root = root
            .claim_touches(TouchClaim::on_move().ask(claim_avatar_orbit_drag))
            .keep_touches(true)
            .on_responder_grant(move |ev: &ResponderEvent| {
                let now = grant_clock.peek_time_secs();
                with_orbit_state(&grant_key, |o| {
                    o.begin_drag(ev.gesture.delta.x.0, ev.gesture.delta.y.0, now);
                });
                grant_clock.trigger_repaint();
            })
            .on_responder_move(move |ev: &ResponderEvent| {
                with_orbit_state(&move_key, |o| {
                    o.update_drag(ev.gesture.delta.x.0, ev.gesture.delta.y.0);
                });
                move_clock.trigger_repaint();
            })
            .on_responder_release(move |ev: &ResponderEvent| {
                let now = release_clock.peek_time_secs();
                with_orbit_state(&release_key, |o| {
                    o.end_drag(ev.gesture.vx, ev.gesture.vy, now);
                });
                release_clock.trigger_repaint();
            })
            .on_responder_terminate(move |ev: &ResponderEvent| {
                let now = terminate_clock.peek_time_secs();
                with_orbit_state(&terminate_key, |o| {
                    o.end_drag(ev.gesture.vx, ev.gesture.vy, now);
                });
                terminate_clock.trigger_repaint();
            })
            .on_press(move || {
                let now = press_clock.peek_time_secs();
                let dragged = with_orbit_state(&press_key, |o| o.recently_dragged(now));
                if !dragged {
                    press_clock.trigger_happy();
                }
            });
    }

    let paint_orbit_key = orbit_key;
    root.child(
        canvas(move || {
            let reduced = reduce_motion();
            let t = clock.time_secs.get();
            clock.observe_repaint();
            let is_dark = dark();
            let palette = AvatarRenderPalette::from_bot_color(tile_color, is_dark);
            let mood = if !reduced && t < clock.happy_until.get() {
                AvatarMood::Happy
            } else {
                AvatarMood::Neutral
            };
            let (prev_state, progress) = if reduced {
                (None, 1.0)
            } else {
                evaluate_blended_transition(&transition_key, target_state, t)
            };
            let curr_pose = compute_pose_with_personality(
                target_state,
                t,
                seed,
                mood,
                None,
                personality,
                reduced,
            );
            let mut pose = if let Some(prev) = prev_state {
                let prev_pose =
                    compute_pose_with_personality(prev, t, seed, mood, None, personality, reduced);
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
            paint_avatar_frame(&frame, size_px)
        })
        .size(px(size_px)),
    )
    .into_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn global_store_test_lock() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    #[test]
    fn evaluate_blended_transition_preserves_inflight_crossfade_past_capacity() {
        let _test_lock = global_store_test_lock();
        let active_key = "test-transition-active-inflight";

        // Seed an avatar in Idle, then trigger an active cross-fade to Working at t = 10.0.
        assert_eq!(
            evaluate_blended_transition(active_key, AvatarMotionState::Idle, 10.0),
            (None, 1.0)
        );
        let (prev, progress) =
            evaluate_blended_transition(active_key, AvatarMotionState::Working, 10.0);
        assert_eq!(prev, Some(AvatarMotionState::Idle));
        assert!(progress.abs() < 1e-4);

        // Insert >64 idle/completed keys while the active transition is still in flight.
        for i in 0..80 {
            let idle_key = format!("test-transition-idle-{i}");
            assert_eq!(
                evaluate_blended_transition(&idle_key, AvatarMotionState::Idle, 10.10),
                (None, 1.0)
            );
        }

        // The active transition must still be cross-fading halfway through instead of snapping.
        let (prev_mid, progress_mid) =
            evaluate_blended_transition(active_key, AvatarMotionState::Working, 10.17);
        assert_eq!(
            prev_mid,
            Some(AvatarMotionState::Idle),
            "in-flight cross-fade must not be wiped when >64 idle keys are inserted"
        );
        assert!(
            (progress_mid - 0.5).abs() < 0.02,
            "expected ~0.5 blend progress, got {progress_mid}"
        );

        // Once BLEND_DURATION has elapsed, the transition settles cleanly.
        assert_eq!(
            evaluate_blended_transition(active_key, AvatarMotionState::Working, 10.40),
            (None, 1.0)
        );
    }

    #[test]
    fn evaluate_blended_transition_evicts_only_oldest_when_all_entries_active() {
        let mut map = HashMap::new();

        // Populate MAX_TRANSITION_ENTRIES simultaneously active transitions with ascending timestamps.
        for i in 0..MAX_TRANSITION_ENTRIES {
            let key = format!("active-{i}");
            let t = 20.0 + i as f32 * 0.001;
            let _ = evaluate_blended_transition_in(&mut map, &key, AvatarMotionState::Idle, t);
            let (prev, _) =
                evaluate_blended_transition_in(&mut map, &key, AvatarMotionState::Working, t);
            assert_eq!(prev, Some(AvatarMotionState::Idle));
        }
        assert_eq!(map.len(), MAX_TRANSITION_ENTRIES);

        // Adding one more key while all 64 transitions are still active must evict only the oldest.
        let t_overflow = 20.0 + MAX_TRANSITION_ENTRIES as f32 * 0.001;
        let _ = evaluate_blended_transition_in(
            &mut map,
            "active-overflow",
            AvatarMotionState::Idle,
            t_overflow,
        );
        assert_eq!(map.len(), MAX_TRANSITION_ENTRIES);
        assert!(
            !map.contains_key("active-0"),
            "oldest active transition should be evicted first"
        );

        // Newer active transitions remain intact and continue blending smoothly.
        let (prev_second, progress_second) = evaluate_blended_transition_in(
            &mut map,
            "active-1",
            AvatarMotionState::Working,
            t_overflow + 0.05,
        );
        assert_eq!(prev_second, Some(AvatarMotionState::Idle));
        assert!(progress_second > 0.0 && progress_second < 1.0);

        let (prev_newest, progress_newest) = evaluate_blended_transition_in(
            &mut map,
            &format!("active-{}", MAX_TRANSITION_ENTRIES - 1),
            AvatarMotionState::Working,
            t_overflow + 0.05,
        );
        assert_eq!(prev_newest, Some(AvatarMotionState::Idle));
        assert!(progress_newest > 0.0 && progress_newest < 1.0);
    }

    #[test]
    fn evaluate_blended_transition_existing_key_fast_path_and_deterministic_tie_break() {
        let mut map = HashMap::new();
        let tied_t = 30.0_f32;

        // Fill all 64 slots with identical timestamps so lexicographical key tie-breaking decides.
        for i in 0..MAX_TRANSITION_ENTRIES {
            let key = format!("tie-{i:02}");
            let _ = evaluate_blended_transition_in(&mut map, &key, AvatarMotionState::Idle, tied_t);
            let (prev, _) =
                evaluate_blended_transition_in(&mut map, &key, AvatarMotionState::Working, tied_t);
            assert_eq!(prev, Some(AvatarMotionState::Idle));
        }
        assert_eq!(map.len(), MAX_TRANSITION_ENTRIES);

        // Updating an existing key at capacity transitions in place without evicting any entry.
        let (prev_hit, progress_hit) = evaluate_blended_transition_in(
            &mut map,
            "tie-10",
            AvatarMotionState::Thinking,
            tied_t + 0.05,
        );
        assert_eq!(prev_hit, Some(AvatarMotionState::Working));
        assert!(progress_hit.abs() < 1e-5);
        assert_eq!(map.len(), MAX_TRANSITION_ENTRIES);
        assert!(map.contains_key("tie-00"));

        // Backward clock jump on an existing key snaps cleanly instead of freezing.
        let (prev_jump, progress_jump) = evaluate_blended_transition_in(
            &mut map,
            "tie-10",
            AvatarMotionState::Thinking,
            tied_t - 5.0,
        );
        assert_eq!(prev_jump, None);
        assert!((progress_jump - 1.0).abs() < 1e-6);

        // Re-activate tie-10 with newer timestamp so all 64 entries are active again.
        let _ = evaluate_blended_transition_in(
            &mut map,
            "tie-10",
            AvatarMotionState::Working,
            tied_t + 0.10,
        );
        assert_eq!(map.len(), MAX_TRANSITION_ENTRIES);

        // Inserting a new key while all 64 are active with tied oldest timestamp evicts "tie-00".
        let _ = evaluate_blended_transition_in(
            &mut map,
            "tie-overflow",
            AvatarMotionState::Idle,
            tied_t + 0.12,
        );
        assert_eq!(map.len(), MAX_TRANSITION_ENTRIES);
        assert!(
            !map.contains_key("tie-00"),
            "deterministic lexicographical tie-breaker should evict tie-00"
        );
        assert!(map.contains_key("tie-01"));
        assert!(map.contains_key("tie-overflow"));
    }

    #[test]
    fn with_orbit_state_stays_bounded_and_preserves_active_orbits() {
        let mut map = HashMap::new();

        // Start one active orbit drag, then insert >64 inactive keys.
        with_orbit_state_in(&mut map, "orbit:dragged", |orbit| {
            orbit.begin_drag(0.0, 0.0, 1.0);
            orbit.update_drag(40.0, 0.0);
        });
        for i in 0..(MAX_ORBIT_ENTRIES + 20) {
            let key = format!("orbit:inactive:{i}");
            let active = with_orbit_state_in(&mut map, &key, |orbit| orbit.is_active());
            assert!(!active);
            assert!(map.len() <= MAX_ORBIT_ENTRIES);
        }
        let still_dragging = with_orbit_state_in(&mut map, "orbit:dragged", |orbit| orbit.dragging);
        assert!(still_dragging, "active orbit must survive inactive churn");

        // Populate 64 active entries: one springing-back (dragging=false) with a newer timestamp
        // and 63 actively dragging (dragging=true) with older timestamps.
        map.clear();
        for i in 0..(MAX_ORBIT_ENTRIES - 1) {
            let key = format!("orbit:active:{i:02}");
            with_orbit_state_in(&mut map, &key, |orbit| {
                orbit.begin_drag(0.0, 0.0, 2.0 + i as f32 * 0.01);
                orbit.update_drag(25.0, 10.0);
            });
        }
        with_orbit_state_in(&mut map, "orbit:springing", |orbit| {
            orbit.begin_drag(0.0, 0.0, 50.0);
            orbit.update_drag(30.0, 0.0);
            orbit.end_drag(0.0, 0.0, 50.0);
            assert!(!orbit.dragging && orbit.is_active());
        });
        assert_eq!(map.len(), MAX_ORBIT_ENTRIES);

        // Overflow must evict the non-dragging active entry before any actively dragging orbit.
        with_orbit_state_in(&mut map, "orbit:drag-new", |orbit| {
            orbit.begin_drag(0.0, 0.0, 60.0);
            orbit.update_drag(25.0, 10.0);
        });
        assert_eq!(map.len(), MAX_ORBIT_ENTRIES);
        assert!(
            !map.contains_key("orbit:springing"),
            "non-dragging orbit should be evicted before actively dragging orbits"
        );
        assert!(map.contains_key("orbit:active:00"));

        // Now push >64 actively dragging orbits and verify hard 64-entry cap and oldest eviction.
        for i in 0..16 {
            let key = format!("orbit:extra:{i:02}");
            with_orbit_state_in(&mut map, &key, |orbit| {
                orbit.begin_drag(0.0, 0.0, 70.0 + i as f32 * 0.01);
                orbit.update_drag(25.0, 10.0);
            });
            assert!(
                map.len() <= MAX_ORBIT_ENTRIES,
                "orbit map exceeded cap: {}",
                map.len()
            );
        }
        assert_eq!(map.len(), MAX_ORBIT_ENTRIES);
        assert!(
            !map.contains_key("orbit:active:00"),
            "oldest actively dragging orbit should be evicted when all 64 are dragging"
        );

        // Existing-key hit at capacity preserves state without evicting.
        let latest_yaw = with_orbit_state_in(&mut map, "orbit:extra:15", |orbit| orbit.yaw);
        assert!(latest_yaw > 0.0);
        assert_eq!(map.len(), MAX_ORBIT_ENTRIES);

        // Also exercise global wrapper past 64 entries.
        let _test_lock = global_store_test_lock();
        for i in 0..(MAX_ORBIT_ENTRIES + 10) {
            let key = format!("test:mobile_global_orbit_bound:{i}");
            let _ = with_orbit_state(&key, |orbit| orbit.is_active());
        }
        let global_len = orbit_store()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len();
        assert!(
            global_len <= MAX_ORBIT_ENTRIES,
            "global orbit store exceeded cap: {global_len}"
        );
    }

    #[test]
    fn orbit_and_transition_stores_recover_from_poisoned_mutexes() {
        let _test_lock = global_store_test_lock();
        let _ = std::thread::spawn(|| {
            let _guard = orbit_store()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            panic!("intentional orbit_store poison");
        })
        .join();
        assert!(orbit_store().lock().is_err());

        let _ = std::thread::spawn(|| {
            let _guard = transition_store()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            panic!("intentional transition_store poison");
        })
        .join();
        assert!(transition_store().lock().is_err());

        // `with_orbit_state` persists drag state across calls even after poisoning.
        let orbit_key = "test:poison_recovery_orbit";
        with_orbit_state(orbit_key, |orbit| {
            orbit.begin_drag(0.0, 0.0, 5.0);
            orbit.update_drag(32.0, -10.0);
        });
        let (dragging, yaw) = with_orbit_state(orbit_key, |orbit| (orbit.dragging, orbit.yaw));
        assert!(dragging);
        assert!(yaw > 0.0);

        // `evaluate_blended_transition` tracks cross-fades even after poisoning.
        let transition_key = "test:poison_recovery_transition";
        assert_eq!(
            evaluate_blended_transition(transition_key, AvatarMotionState::Idle, 40.0),
            (None, 1.0)
        );
        let (prev, progress) =
            evaluate_blended_transition(transition_key, AvatarMotionState::Working, 40.0);
        assert_eq!(prev, Some(AvatarMotionState::Idle));
        assert!(progress.abs() < 1e-4);
        let (prev_mid, progress_mid) =
            evaluate_blended_transition(transition_key, AvatarMotionState::Working, 40.17);
        assert_eq!(prev_mid, Some(AvatarMotionState::Idle));
        assert!((progress_mid - 0.5).abs() < 0.02);
    }
}
