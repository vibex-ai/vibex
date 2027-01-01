//! Cooldown-protected hover micro-interaction icons for Native Shell (`nsh`)
//! Bot Space surfaces.
//!
//! Mirrors the desktop workbench's vector micro-interactions with:
//! - exact resting geometry parity with [`crate::icons`] (`24×24`, stroke `1.85`),
//! - smooth `300 ms` transitions that reverse continuously on mid-flight leave,
//! - `650 ms` enter / `450 ms` leave cooldowns so jittery edge crossings never
//!   make buttons twitch,
//! - zero idle frames (`0 Hz` once settled) and automatic `reduce_motion` opt-out.

use std::{
    cell::RefCell,
    collections::HashMap,
    f32::consts::{FRAC_PI_2, FRAC_PI_4, PI, TAU},
    time::{Duration, Instant},
};

use nsh_base::button;
use nsh_core::{
    canvas::{LineCap, LineJoin},
    element::PointerEvents,
    geometry::{Bounds, Radians},
    prelude::*,
};

use crate::{icons, theme::with_alpha};
use vibex_ui::icon_hover::{IconHover, MORPH_DURATION};

const FRAME_STEP: Duration = Duration::from_millis(16);

#[derive(Clone, Copy)]
struct CooldownState {
    hover: IconHover,
    generation: u64,
}

thread_local! {
    static BOT_ICON_COOLDOWNS: RefCell<HashMap<String, CooldownState>> = RefCell::new(HashMap::new());
}

/// Catalog of Bot NSH icons supporting hover micro-interactions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BotAnimatedIconKind {
    /// `+`: smooth 90° spring rotation.
    Plus,
    /// `×`: smooth 90° rotation with subtle pinch.
    Close,
    /// Magnifying glass: gentle up-left nudge and slight lens expansion.
    Search,
    /// Filter funnel: subtle tilt with a filtered drop emerging from the spout.
    Funnel,
    /// Paperclip: cached SVG sprite with a gentle tilted swing.
    Paperclip,
    /// Microphone: gentle capsule tilt with subtle sound-wave arcs blooming.
    Mic,
    /// Speech bubble: gentle tilt with two subtle lines drawing in.
    MessageCircle,
    /// Pop-out window: top-right arrow gliding smoothly outward diagonally.
    PopoutWindow,
    /// Send arrow: smooth upward glide.
    ArrowUp,
    /// Copy sheets: front sheet gliding gently down-right from rear sheet.
    Copy,
    /// Reply arrow: curved arrow nudging smoothly left.
    Reply,
}

#[inline]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn ease_in_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        2.0 * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(2) * 0.5
    }
}

#[inline]
fn ease_out_expo(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t >= 1.0 {
        1.0
    } else {
        1.0 - 2.0_f32.powf(-10.0 * t)
    }
}

#[inline]
fn ease_out_back(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    const C1: f32 = 1.35;
    const C3: f32 = C1 + 1.0;
    let u = t - 1.0;
    1.0 + C3 * u * u * u + C1 * u * u
}

/// Evaluates whether a hover transition on `key` should animate, enforcing
/// per-key enter/leave cooldowns so rapid edge jitter never twitches the icon.
fn decide_transition_at(
    store: &mut HashMap<String, CooldownState>,
    key: &str,
    hovered: bool,
    reduced: bool,
    now: Instant,
) -> Option<(f32, u64)> {
    // Keep the thread-local table bounded across long sessions.
    if store.len() > 256 {
        store.retain(|_, state| state.hover.is_hovered() || state.hover.is_cooling_down(now));
    }

    let entry = store.entry(key.to_string()).or_insert(CooldownState {
        hover: IconHover::default(),
        generation: 0,
    });

    if !entry.hover.set_hover(hovered, reduced, now, MORPH_DURATION) {
        return None;
    }

    entry.generation = entry.generation.wrapping_add(1);
    Some((if hovered { 1.0 } else { 0.0 }, entry.generation))
}

fn current_generation(key: &str) -> u64 {
    BOT_ICON_COOLDOWNS.with(|store| store.borrow().get(key).map_or(0, |st| st.generation))
}

/// Reactive hover animation handle for one NSH icon button.
#[derive(Clone)]
pub struct BotIconHover {
    key: String,
    progress: Signal<f32>,
}

impl BotIconHover {
    /// Creates a new reactive hover driver scoped to the current NSH owner.
    pub fn new(key: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            progress: signal(0.0_f32),
        }
    }

    /// Current linear hover progress (`0.0..=1.0`).
    pub fn progress(&self) -> f32 {
        self.progress.get()
    }

    /// Starts a smooth hover-in transition unless suppressed by reduced motion
    /// or the per-key cooldown window.
    pub fn enter(&self) {
        self.trigger(true);
    }

    /// Smoothly reverses an active hover transition back to rest (`0.0`).
    pub fn leave(&self) {
        self.trigger(false);
    }

    fn trigger(&self, hovered: bool) {
        let reduced = crate::effective_reduce_motion();
        let now = Instant::now();
        let decision = BOT_ICON_COOLDOWNS.with(|store| {
            decide_transition_at(&mut store.borrow_mut(), &self.key, hovered, reduced, now)
        });

        if reduced {
            if self.progress.get_untracked() != 0.0 {
                let _ = self.progress.try_set(0.0);
            }
            return;
        }
        let Some((target, generation)) = decision else {
            return;
        };

        let start_val = self.progress.get_untracked();
        if (start_val - target).abs() < 1e-4 {
            return;
        }
        let started = now;
        let progress = self.progress;
        let key = self.key.clone();

        spawn(async move {
            let total_secs = MORPH_DURATION.as_secs_f32();
            loop {
                timer(FRAME_STEP).await;
                if crate::effective_reduce_motion() {
                    let _ = progress.try_set(0.0);
                    break;
                }
                if current_generation(&key) != generation {
                    break;
                }
                let raw = (started.elapsed().as_secs_f32() / total_secs).clamp(0.0, 1.0);
                let next = lerp(start_val, target, raw);
                if !progress.try_set(next) {
                    break;
                }
                if raw >= 1.0 {
                    break;
                }
            }
        });
    }
}

/// Renders an animated Bot NSH icon bound to `hover` with a reactive color closure.
pub fn bot_animated_icon_reactive(
    kind: BotAnimatedIconKind,
    hover: BotIconHover,
    size_px: f32,
    fg: impl Fn() -> Hsla + Copy + 'static,
) -> AnyElement {
    if kind == BotAnimatedIconKind::Paperclip {
        let rotate_hover = hover.clone();
        let scale_hover = hover;
        return svg(icons::paperclip())
            .size(px(size_px))
            .flex_shrink_0()
            .pointer_events(PointerEvents::None)
            .text_color(fg)
            .rotate(move || {
                let t = if crate::effective_reduce_motion() {
                    0.0
                } else {
                    rotate_hover.progress()
                };
                let smooth = ease_in_out(t);
                let wave = (t * PI).sin();
                Radians((-12.0_f32 * smooth + 6.0 * wave).to_radians())
            })
            .scale(move || {
                let t = if crate::effective_reduce_motion() {
                    0.0
                } else {
                    scale_hover.progress()
                };
                1.0 + 0.04 * ease_in_out(t)
            })
            .into_element();
    }

    canvas(move || {
        let t = if crate::effective_reduce_motion() {
            0.0
        } else {
            hover.progress()
        };
        paint_bot_icon(kind, t, size_px, fg())
    })
    .w(px(size_px))
    .h(px(size_px))
    .flex_shrink_0()
    .pointer_events(PointerEvents::None)
    .into_element()
}

/// Renders an animated Bot NSH icon bound to `hover` with a static ink color.
pub fn bot_animated_icon(
    kind: BotAnimatedIconKind,
    hover: BotIconHover,
    size_px: f32,
    fg: Hsla,
) -> AnyElement {
    bot_animated_icon_reactive(kind, hover, size_px, move || fg)
}

/// Drop-in animated twin of [`crate::controls::icon_btn`]: keeps the exact
/// circular seat, hover fill, and active press scale without extra chrome.
#[allow(clippy::too_many_arguments)]
pub fn animated_icon_btn(
    key: impl Into<String>,
    kind: BotAnimatedIconKind,
    box_px: f32,
    icon_px: f32,
    fg: Hsla,
    hover_bg: Hsla,
    fill_bg: Option<Hsla>,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let hover = BotIconHover::new(key);
    let enter_hover = hover.clone();
    let leave_hover = hover.clone();
    let mut btn = button()
        .on_press(on_press)
        .on_mouse_enter(move |_ev: &MouseEvent| enter_hover.enter())
        .on_mouse_leave(move |_ev: &MouseEvent| leave_hover.leave())
        .size(px(box_px))
        .flex_shrink_0()
        .rounded_full()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .transition_all()
        .duration(140.0)
        .ease_out()
        .hover(move |s| s.bg(hover_bg))
        .active(|s| s.scale(0.92).opacity(0.8));

    if let Some(bg) = fill_bg {
        btn = btn.bg(bg);
    }

    btn.child(bot_animated_icon(kind, hover, icon_px, fg))
}

// ---------------------------------------------------------------------------
// 24×24 NSH Painter vector icon implementations
// ---------------------------------------------------------------------------

fn styled_stroke(p: Painter, color: Hsla, width: f32) -> Painter {
    p.stroke_color(color)
        .line_width(width)
        .line_cap(LineCap::Round)
        .line_join(LineJoin::Round)
        .stroke()
}

fn paint_bot_icon(kind: BotAnimatedIconKind, t: f32, size_px: f32, color: Hsla) -> Painter {
    let scale = (size_px / 24.0).max(0.1);
    let p = Painter::new().save().scale(scale, scale);
    let p = match kind {
        BotAnimatedIconKind::Plus => paint_plus(p, t, color),
        BotAnimatedIconKind::Close => paint_close(p, t, color),
        BotAnimatedIconKind::Search => paint_search(p, t, color),
        BotAnimatedIconKind::Funnel => paint_funnel(p, t, color),
        BotAnimatedIconKind::Mic => paint_mic(p, t, color),
        BotAnimatedIconKind::MessageCircle => paint_message_circle(p, t, color),
        BotAnimatedIconKind::PopoutWindow => paint_popout_window(p, t, color),
        BotAnimatedIconKind::ArrowUp => paint_arrow_up(p, t, color),
        BotAnimatedIconKind::Copy => paint_copy(p, t, color),
        BotAnimatedIconKind::Reply => paint_reply(p, t, color),
        BotAnimatedIconKind::Paperclip => p,
    };
    p.restore()
}

fn paint_plus(p: Painter, t: f32, color: Hsla) -> Painter {
    let angle = ease_out_back(t) * FRAC_PI_2;
    let sc = 1.0 + (t * PI).sin() * 0.06;
    let p = p
        .save()
        .translate(12.0, 12.0)
        .rotate(angle)
        .scale(sc, sc)
        .translate(-12.0, -12.0)
        .begin_path()
        .move_to(12.0, 5.0)
        .line_to(12.0, 19.0)
        .move_to(5.0, 12.0)
        .line_to(19.0, 12.0);
    styled_stroke(p, color, 1.85).restore()
}

fn paint_close(p: Painter, t: f32, color: Hsla) -> Painter {
    let angle = ease_out_back(t) * FRAC_PI_2;
    let sc = 1.0 - (t * PI).sin() * 0.08;
    let p = p
        .save()
        .translate(12.0, 12.0)
        .rotate(angle)
        .scale(sc, sc)
        .translate(-12.0, -12.0)
        .begin_path()
        .move_to(18.0, 6.0)
        .line_to(6.0, 18.0)
        .move_to(6.0, 6.0)
        .line_to(18.0, 18.0);
    styled_stroke(p, color, 1.85).restore()
}

fn paint_search(p: Painter, t: f32, color: Hsla) -> Painter {
    let smooth = ease_in_out(t);
    let wave = (t * PI).sin();
    let shift = -0.75 * wave - 0.45 * smooth;
    let cx = 11.0 + shift;
    let cy = 11.0 + shift;
    let r = 7.5 + 0.4 * smooth;
    let hx = cx + r * FRAC_PI_4.cos();
    let hy = cy + r * FRAC_PI_4.sin();

    let p = p
        .begin_path()
        .arc(cx, cy, r, 0.0, TAU)
        .move_to(hx, hy)
        .line_to(20.0 + shift * 0.55, 20.0 + shift * 0.55);
    styled_stroke(p, color, 1.85)
}

fn paint_funnel(p: Painter, t: f32, color: Hsla) -> Painter {
    let wave = (t * PI).sin();
    let angle = (-10.0_f32 * wave).to_radians();
    let lift = -0.75 * wave;

    let p = p
        .save()
        .translate(12.0, 9.0 + lift)
        .rotate(angle)
        .translate(-12.0, -9.0)
        .begin_path()
        .move_to(22.0, 3.0)
        .line_to(2.0, 3.0)
        .line_to(10.0, 12.46)
        .line_to(10.0, 19.0)
        .line_to(14.0, 21.0)
        .line_to(14.0, 12.46)
        .close_path();
    let mut p = styled_stroke(p, color, 1.85).restore();

    if t > 0.10 && t < 0.96 {
        let s = ((t - 0.10) / 0.86).clamp(0.0, 1.0);
        let drop_y = lerp(19.8, 22.3, ease_out_expo(s));
        p = p
            .begin_path()
            .arc(12.0, drop_y, 1.2, 0.0, TAU)
            .fill_color(with_alpha(color, (s * PI).sin()))
            .fill();
    }
    p
}

fn paint_mic(p: Painter, t: f32, color: Hsla) -> Painter {
    let smooth = ease_in_out(t);
    let wave = (t * PI).sin();
    let tilt = (-7.5_f32 * wave).to_radians();
    let lift = -0.7 * wave;

    // Exact `icons::mic()` capsule: x=9..15, y=2..15, r=3.
    let p = p
        .save()
        .translate(12.0, 10.0 + lift)
        .rotate(tilt)
        .translate(-12.0, -10.0)
        .begin_path()
        .round_rect(
            Bounds::new(point(px(9.0), px(2.0)), size(px(6.0), px(13.0))),
            px(3.0),
        );
    let mut p = styled_stroke(p, color, 1.85).restore();

    // Exact cradle arc `M19 10 v2 a7 7 0 0 1-14 0 v-2` + stand `M12 19 v3`.
    p = p
        .begin_path()
        .move_to(19.0, 10.0)
        .line_to(19.0, 12.0)
        .arc(12.0, 12.0, 7.0, 0.0, PI)
        .line_to(5.0, 10.0)
        .move_to(12.0, 19.0)
        .line_to(12.0, 22.0);
    p = styled_stroke(p, color, 1.85);

    // Subtle acoustic wave arcs blooming softly beside the capsule on hover.
    if t > 0.05 {
        let wave_alpha = smooth * 0.78;
        let spread = 0.8 * smooth;
        p = p
            .begin_path()
            .arc(12.0, 8.5, 5.4 + spread, -0.55, 0.55)
            .move_to(
                12.0 + (5.4 + spread) * (PI - 0.55).cos(),
                8.5 + (5.4 + spread) * (PI - 0.55).sin(),
            )
            .arc(12.0, 8.5, 5.4 + spread, PI - 0.55, PI + 0.55);
        p = styled_stroke(p, with_alpha(color, wave_alpha), 1.5);
    }
    p
}

fn paint_message_circle(p: Painter, t: f32, color: Hsla) -> Painter {
    let wave = (t * PI).sin();
    let tilt = (-6.0_f32 * wave).to_radians();
    let lift = -0.6 * wave;

    // Exact `icons::message_circle()`: circle centered at (12, 12) r=9 with tail to (2, 22).
    let start_a = (16.1_f32 - 12.0).atan2(4.0 - 12.0);
    let end_a = (20.0_f32 - 12.0).atan2(7.9 - 12.0) + TAU;
    let p = p
        .save()
        .translate(12.0, 12.0 + lift)
        .rotate(tilt)
        .translate(-12.0, -12.0)
        .begin_path()
        .move_to(2.0, 22.0)
        .line_to(4.0, 16.1)
        .arc(12.0, 12.0, 9.0, start_a, end_a)
        .close_path();
    let mut p = styled_stroke(p, color, 1.85);

    if t > 0.04 {
        let l1 = ease_out_expo((t * 1.45).clamp(0.0, 1.0));
        let l2 = ease_out_expo(((t - 0.16) * 1.45).clamp(0.0, 1.0));
        let alpha = (t * 2.2).clamp(0.0, 1.0);
        p = p.begin_path();
        if l1 > 0.02 {
            p = p.move_to(8.0, 10.2).line_to(8.0 + 7.8 * l1, 10.2);
        }
        if l2 > 0.02 {
            p = p.move_to(8.0, 13.8).line_to(8.0 + 5.2 * l2, 13.8);
        }
        p = styled_stroke(p, with_alpha(color, alpha), 1.65);
    }
    p.restore()
}

fn paint_popout_window(p: Painter, t: f32, color: Hsla) -> Painter {
    let spring = ease_out_back(t);
    let d = 1.55 * spring;

    // Exact outer frame `M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6`.
    let mut p = p
        .begin_path()
        .move_to(18.0, 13.0)
        .line_to(18.0, 19.0)
        .arc(16.0, 19.0, 2.0, 0.0, FRAC_PI_2)
        .line_to(5.0, 21.0)
        .arc(5.0, 19.0, 2.0, FRAC_PI_2, PI)
        .line_to(3.0, 8.0)
        .arc(5.0, 8.0, 2.0, PI, PI + FRAC_PI_2)
        .line_to(11.0, 6.0);
    p = styled_stroke(p, color, 1.85);

    // Arrow head & shaft gliding cleanly outward up-right.
    let tip_x = (21.0 + d).min(22.8);
    let tip_y = (3.0 - d).max(1.2);
    p = p
        .begin_path()
        .move_to(tip_x - 6.0, tip_y)
        .line_to(tip_x, tip_y)
        .line_to(tip_x, tip_y + 6.0)
        .move_to(10.0 + d * 0.4, 14.0 - d * 0.4)
        .line_to(tip_x, tip_y);
    styled_stroke(p, color, 1.85)
}

fn paint_arrow_up(p: Painter, t: f32, color: Hsla) -> Painter {
    let expo = ease_out_expo(t);
    let wave = (t * PI).sin();
    let dy = -(1.55 * expo + 0.55 * wave);

    // Exact `icons::arrow_up()`: shaft (12, 19)->(12, 5), chevron (6, 11)-(12, 5)-(18, 11).
    let p = p
        .begin_path()
        .move_to(12.0, (19.0 + dy + 0.7 * wave).min(21.0))
        .line_to(12.0, (5.0 + dy).max(2.6))
        .move_to(6.0, (11.0 + dy).max(8.6))
        .line_to(12.0, (5.0 + dy).max(2.6))
        .line_to(18.0, (11.0 + dy).max(8.6));
    styled_stroke(p, color, 1.85)
}

fn paint_copy(p: Painter, t: f32, color: Hsla) -> Painter {
    let expo = ease_out_expo(t);
    let front_d = 0.85 * expo;
    let back_d = -0.45 * expo;

    // Back sheet `M5 15 H4 a2 2 0 0 1-2-2 V4 a2 2 0 0 1 2-2 h9 a2 2 0 0 1 2 2 v1`.
    let mut p = p
        .begin_path()
        .move_to(5.0 + back_d, 15.0 + back_d)
        .line_to(4.0 + back_d, 15.0 + back_d)
        .arc(4.0 + back_d, 13.0 + back_d, 2.0, FRAC_PI_2, PI)
        .line_to(2.0 + back_d, 4.0 + back_d)
        .arc(4.0 + back_d, 4.0 + back_d, 2.0, PI, PI + FRAC_PI_2)
        .line_to(13.0 + back_d, 2.0 + back_d)
        .arc(13.0 + back_d, 4.0 + back_d, 2.0, -FRAC_PI_2, 0.0)
        .line_to(15.0 + back_d, 5.0 + back_d);
    p = styled_stroke(p, color, 1.85);

    // Front sheet `rect(9, 9, 13, 13, rx=2.5)`.
    p = p.begin_path().round_rect(
        Bounds::new(
            point(px(9.0 + front_d), px(9.0 + front_d)),
            size(px(13.0), px(13.0)),
        ),
        px(2.5),
    );
    styled_stroke(p, color, 1.85)
}

fn paint_reply(p: Painter, t: f32, color: Hsla) -> Painter {
    let expo = ease_out_expo(t);
    let dx = -1.65 * expo;

    // Exact `icons::reply()`: chevron (9,17)-(4,12)-(9,7), shaft M20 18 v-2 a4 4 0 0 0-4-4 H4.
    let p = p
        .begin_path()
        .move_to(9.0 + dx, 17.0)
        .line_to(4.0 + dx, 12.0)
        .line_to(9.0 + dx, 7.0)
        .move_to(20.0 + dx * 0.4, 18.0)
        .line_to(20.0 + dx * 0.4, 16.0)
        .arc_counterclockwise(16.0 + dx * 0.4, 16.0, 4.0, 0.0, -FRAC_PI_2)
        .line_to(4.0 + dx, 12.0);
    styled_stroke(p, color, 1.85)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cooldown_suppresses_rapid_retrigger_and_allows_after_expiry() {
        let mut store = HashMap::new();
        let t0 = Instant::now();
        let ms = |m: u64| t0 + Duration::from_millis(m);

        // First enter succeeds.
        assert!(decide_transition_at(&mut store, "mic", true, false, t0).is_some());
        // Leave succeeds and sets leave cooldown.
        assert!(decide_transition_at(&mut store, "mic", false, false, ms(200)).is_some());
        // Rapid re-enter within cooldown is suppressed.
        assert!(decide_transition_at(&mut store, "mic", true, false, ms(400)).is_none());
        // After cooldown expires (650ms), re-enter animates cleanly again.
        assert!(decide_transition_at(&mut store, "mic", true, false, ms(700)).is_some());
    }

    #[test]
    fn leave_after_long_hover_still_applies_leave_cooldown() {
        let mut store = HashMap::new();
        let t0 = Instant::now();
        let ms = |m: u64| t0 + Duration::from_millis(m);

        assert!(decide_transition_at(&mut store, "plus", true, false, t0).is_some());
        // Leave after 2s of steady hover.
        assert!(decide_transition_at(&mut store, "plus", false, false, ms(2000)).is_some());
        // Immediate edge-jitter re-enter 100ms later is suppressed.
        assert!(decide_transition_at(&mut store, "plus", true, false, ms(2100)).is_none());
        // Deliberate re-enter 500ms after leave succeeds.
        assert!(decide_transition_at(&mut store, "plus", true, false, ms(2500)).is_some());
    }

    #[test]
    fn reduced_motion_cancels_the_current_transition_and_allows_future_motion() {
        let mut store = HashMap::new();
        let t0 = Instant::now();
        let ms = |m: u64| t0 + Duration::from_millis(m);

        let (_, generation) = decide_transition_at(&mut store, "mic", true, false, t0).unwrap();
        assert!(decide_transition_at(&mut store, "mic", false, true, ms(100)).is_some());
        assert!(current_generation_in(&store, "mic") > generation);
        assert!(decide_transition_at(&mut store, "mic", false, false, ms(200)).is_none());
        assert!(decide_transition_at(&mut store, "mic", true, false, ms(210)).is_some());
    }

    fn current_generation_in(store: &HashMap<String, CooldownState>, key: &str) -> u64 {
        store.get(key).map_or(0, |state| state.generation)
    }
}
