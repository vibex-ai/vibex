//! Procedural volumetric Bot avatars rendered via Native Shell (`nsh`) Canvas
//! for live animated focal views and standalone SVG for compact badges & groups.

use std::{
    collections::HashMap,
    sync::{Mutex, OnceLock},
    time::Duration,
};

use nsh_core::{
    canvas::{CanvasGradient, FillRule, LineCap, LineJoin},
    element::{ImageSrc, PointerEvents},
    prelude::*,
};
use vibex_core::{BotAvatar, BotAvatarKind, BotExpressionState};
use vibex_ui::bot_avatar::{
    AvatarFrame, AvatarMood, AvatarMotionState, AvatarRenderPalette, AvatarRgba,
    BotIdlePersonality, CHEER_REACTION_COUNT, DEFAULT_AVATAR_DEPTH, ProjectedEye, ProjectedRibbon,
    SliceFillRule, blend_poses, compute_pose_with_personality, gallery_presets,
    get_or_build_volume, hash_seed, project_frame, render_bot_avatar_svg, resolve_bot_silhouette,
};

use crate::theme::bot_palette;

/// Shared lightweight 30fps animation clock owned by `BotMainRoot` so focal
/// volumetric avatars animate smoothly without resetting across snapshot pushes.
#[derive(Clone, Copy)]
pub struct AvatarLiveClock {
    time_secs: Signal<f32>,
    happy_until: Signal<f32>,
    cheering_started_at: Signal<f32>,
    cheering_until: Signal<f32>,
    cheering_seed: Signal<u32>,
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
/// component (automatically cancelled on unmount, pauses under reduced motion).
pub fn use_avatar_clock() -> AvatarLiveClock {
    let time_secs = signal(0.0_f32);
    let happy_until = signal(0.0_f32);
    let cheering_started_at = signal(0.0_f32);
    let cheering_until = signal(0.0_f32);
    let cheering_seed = signal(0_u32);

    spawn(async move {
        let mut elapsed = 0.0_f32;
        loop {
            timer(Duration::from_millis(33)).await;
            if !reduce_motion() {
                elapsed += 0.033;
                time_secs.set(elapsed);
            }
        }
    });

    AvatarLiveClock {
        time_secs,
        happy_until,
        cheering_started_at,
        cheering_until,
        cheering_seed,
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
    let scale = (size_px / 100.0).max(0.1);
    let mut p = p.save().translate(x, y).scale(scale, scale);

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
        p = p
            .fill_color(avatar_rgba_to_hsla(slice.fill))
            .fill_with(rule);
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
/// Smoothly cross-fades across state changes (`Idle`, `Working`, `NeedsYou`,
/// `Waiting`, `Paused`, `Celebration`) and automatically honors `reduce_motion()`.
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
        size_px,
        dark,
        show_working_halo,
        clock,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
fn render_bot_avatar_live(
    seed_key: &str,
    avatar: &BotAvatar,
    expression: BotExpressionState,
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
    let target_state = AvatarMotionState::from(expression);
    let seed = hash_seed(seed_key);
    let transition_key = format!("{seed_key}:{}", spec.id);
    let is_working = show_working_halo && matches!(expression, BotExpressionState::Working);

    if interactive {
        root = root
            .cursor_pointer()
            .on_press(move || clock.trigger_happy());
    }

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
                let reduced = reduce_motion();
                let t = clock.time_secs.get();
                let mood = if !reduced && t < clock.cheering_until.get() {
                    AvatarMood::Cheering
                } else if !reduced && t < clock.happy_until.get() {
                    AvatarMood::Happy
                } else {
                    AvatarMood::Neutral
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
                    None,
                    personality,
                    reduced,
                );
                let pose = if let Some(prev) = prev_state {
                    let prev_pose = compute_pose_with_personality(
                        prev,
                        pose_t,
                        pose_seed,
                        mood,
                        None,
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
        );

    root
}

/// Renders a crisp static frameless volumetric Bot avatar (for lists, message
/// bubbles, and emoji badges) with optional working pulse halo.
pub fn bot_avatar_circle(
    avatar: &BotAvatar,
    expression: BotExpressionState,
    size_px: f32,
    dark: bool,
    show_working_halo: bool,
) -> impl IntoElement {
    let svg_markup = bot_avatar_svg(avatar, expression, dark);
    let pal = bot_palette(avatar.tile_color, dark);
    let is_working = show_working_halo && matches!(expression, BotExpressionState::Working);

    view()
        .relative()
        .size(px(size_px))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .child(when(
            move || is_working,
            move || {
                view()
                    .absolute()
                    .inset(px(-3.0))
                    .rounded_full()
                    .border_2()
                    .border_color(pal.accent)
                    .opacity(0.65)
                    .animate_ping()
            },
        ))
        .child(image(ImageSrc::svg_markup(&svg_markup)).size(px(size_px)))
}

/// Renders a native-IM-style overlapping clustered group avatar (up to 3 member Bots).
pub fn bot_group_avatar(
    members: &[(BotAvatar, BotExpressionState)],
    size_px: f32,
    _cutout_bg: Hsla,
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

    let sub = (size_px * 0.62).round();
    let positions: &[(f32, f32)] = if members.len() == 2 {
        &[(0.0, 0.0), (size_px - sub, size_px - sub)]
    } else {
        &[
            ((size_px - sub) * 0.5, 0.0),
            (0.0, size_px - sub),
            (size_px - sub, size_px - sub),
        ]
    };

    for (idx, (x, y)) in positions.iter().enumerate() {
        if let Some((av, exp)) = members.get(idx) {
            let markup = bot_avatar_svg(av, *exp, dark);
            container = container.child(
                view()
                    .absolute()
                    .left(px(*x))
                    .top(px(*y))
                    .size(px(sub))
                    .child(image(ImageSrc::svg_markup(&markup)).size(px(sub))),
            );
        }
    }

    container
}
