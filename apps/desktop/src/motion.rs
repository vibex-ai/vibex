//! Motion kit — the shared easing curves, entrance specs, and animated hover
//! washes used across the desktop workbench.
//!
//! GPUI's `.hover()` styles snap by construction — the wash applies the frame
//! the pointer enters. The app-level convention is Tailwind `transition-colors`
//! (150ms, cubic-bezier(0.4, 0, 0.2, 1)) on every interactive wash, so hover
//! states fade. The [`HoverFades`] store below drives that manually: a
//! per-element-key hover progress, advanced from wall time on each render, with
//! [`schedule_hover_frames`] keeping frames coming while any fade is mid-flight.
//!
//! A fade is owned by the view whose render reads it, and a flip notifies that
//! owner — not the window. `Window::refresh` marks the whole window dirty and
//! sets `refreshing`, which defeats every `.cached()` subtree in the path; a
//! hover over one row would then rebuild the code workbench, the terminal and
//! the management centre as well.
//!
//! Never use `with_animation` for hover blends: its element-id-keyed clock
//! replays from 0 on remount, and a remount mid-hover is a full-opacity flash.
//!
//! Reduced motion: gpui's `App::reduce_motion` flag is honored automatically by
//! every `with_animation` element — oneshots snap to their end state, repeating
//! ones to their start state, and no frames are scheduled. The hover fades read
//! the same flag in [`hover_listener`] and snap instead of tweening. The
//! effective flag is the OR of the user's reduced-motion preference and — only
//! while the "pause animation when inactive" setting is on — the window not
//! being active.
//!
//! That flag only reaches elements built on `with_animation`. Animation-driven
//! frames the app schedules itself (status spinners, the terminal cursor blink,
//! the turn timer) are not covered by it, so each one asks
//! [`pauses_while_inactive`] before standing still — they save power in a
//! backgrounded window only when the user asked for that trade.
//!
//! translateY is implemented as a `top` inset: taffy applies relative insets
//! after layout, so — like a CSS transform — siblings never move. Entrances
//! never set `position` themselves; an element's own positioning (relative is
//! the gpui default) must survive the animation untouched.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui::{
    Animation, AnimationElement, AnyElement, App, AppContext as _, Bounds, Context, Element,
    ElementId, Empty, Entity, EntityId, GlobalElementId, Hsla, InspectorElementId,
    InteractiveElement as _, IntoElement, LayoutId, ParentElement as _, Pixels, Render, Rgba,
    SharedString, Style, StyleRefinement, Styled, Window, WindowId, div, fill, point, px, size,
};
use gpui_component::StyledExt as _;
use vibex_ui::icon_hover::{IconHover, MORPH_DURATION};

pub use gpui::AnimationExt;

// ---------------------------------------------------------------------------
// Cubic bezier
// ---------------------------------------------------------------------------

/// A CSS `cubic-bezier(x1, y1, x2, y2)` timing function (endpoints fixed at
/// (0,0) and (1,1)). Evaluation solves x(t) = input by Newton iteration with a
/// bisection fallback — the standard UnitBezier approach.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CubicBezier {
    pub x1: f32,
    pub y1: f32,
    pub x2: f32,
    pub y2: f32,
}

impl CubicBezier {
    pub const fn new(x1: f32, y1: f32, x2: f32, y2: f32) -> Self {
        Self { x1, y1, x2, y2 }
    }

    fn coefficients(a: f32, b: f32) -> (f32, f32) {
        let c = 3.0 * a;
        let bb = 3.0 * (b - a) - c;
        let aa = 1.0 - c - bb;
        (aa, bb)
    }

    fn sample_x(&self, t: f32) -> f32 {
        let (a, b) = Self::coefficients(self.x1, self.x2);
        ((a * t + b) * t + 3.0 * self.x1) * t
    }

    fn sample_y(&self, t: f32) -> f32 {
        let (a, b) = Self::coefficients(self.y1, self.y2);
        ((a * t + b) * t + 3.0 * self.y1) * t
    }

    fn sample_x_derivative(&self, t: f32) -> f32 {
        let (a, b) = Self::coefficients(self.x1, self.x2);
        (3.0 * a * t + 2.0 * b) * t + 3.0 * self.x1
    }

    /// Curve parameter `t` for a given progress `x` (both 0..1).
    fn solve_t_for_x(&self, x: f32) -> f32 {
        // Newton–Raphson.
        let mut t = x;
        for _ in 0..8 {
            let err = self.sample_x(t) - x;
            if err.abs() < 1e-6 {
                return t;
            }
            let d = self.sample_x_derivative(t);
            if d.abs() < 1e-6 {
                break;
            }
            t -= err / d;
        }
        // Bisection fallback (x(t) is monotonic for valid CSS beziers).
        let (mut lo, mut hi) = (0.0_f32, 1.0_f32);
        for _ in 0..32 {
            let mid = (lo + hi) / 2.0;
            if self.sample_x(mid) < x {
                lo = mid
            } else {
                hi = mid
            }
        }
        (lo + hi) / 2.0
    }

    /// Eased output for input progress `x ∈ [0,1]` (clamped).
    pub fn eval(&self, x: f32) -> f32 {
        if x <= 0.0 {
            return 0.0;
        }
        if x >= 1.0 {
            return 1.0;
        }
        // f32 rounding can push sample_y a hair past 1.0; gpui's animation
        // element asserts `delta ∈ [0,1]` and aborts, so clamp the output hard.
        self.sample_y(self.solve_t_for_x(x)).clamp(0.0, 1.0)
    }

    /// This curve as a gpui easing closure.
    pub fn easing(self) -> impl Fn(f32) -> f32 + 'static {
        move |x| self.eval(x)
    }
}

/// Signature entrance curve — CSS `cubic-bezier(0.16, 1, 0.3, 1)`.
pub const EASE_OUT_EXPO: CubicBezier = CubicBezier::new(0.16, 1.0, 0.3, 1.0);
/// Sidebar resort glide — CSS `cubic-bezier(0.22, 1, 0.36, 1)`.
pub const EASE_RESORT: CubicBezier = CubicBezier::new(0.22, 1.0, 0.36, 1.0);
/// CSS `ease-out` — width/height transitions.
pub const EASE_OUT: CubicBezier = CubicBezier::new(0.0, 0.0, 0.58, 1.0);
/// CSS `ease` — quick fades, menu/dialog pops.
pub const EASE: CubicBezier = CubicBezier::new(0.25, 0.1, 0.25, 1.0);
/// CSS `ease-in-out` — scroll glides.
pub const EASE_IN_OUT: CubicBezier = CubicBezier::new(0.42, 0.0, 0.58, 1.0);
/// Tailwind's default transition curve — CSS `cubic-bezier(0.4, 0, 0.2, 1)`.
/// The temporal blend every interactive hover wash rides.
pub const EASE_TAILWIND: CubicBezier = CubicBezier::new(0.4, 0.0, 0.2, 1.0);

/// Subtle spring overshoot curve for vector icon hover micro-interactions.
///
/// Unlike [`CubicBezier::eval`], this intentionally allows a small overshoot
/// above `1.0` (peak ≈ `1.08` with `c1 = 1.35`) so articulated icon parts feel
/// tactile without bouncing excessively.
pub fn ease_out_back(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    const C1: f32 = 1.35;
    const C3: f32 = C1 + 1.0;
    let u = t - 1.0;
    1.0 + C3 * u * u * u + C1 * u * u
}

// ---------------------------------------------------------------------------
// Motion specs (the catalog)
// ---------------------------------------------------------------------------

/// One catalog entry: duration + optional delay + curve. The delay is folded
/// into the gpui animation timeline (gpui `Animation` has no native delay): the
/// animation runs for `delay + duration` and [`MotionSpec::progress`] holds 0
/// until the delay has elapsed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MotionSpec {
    pub duration_ms: u64,
    pub delay_ms: u64,
    pub curve: CubicBezier,
}

impl MotionSpec {
    pub const fn new(duration_ms: u64, curve: CubicBezier) -> Self {
        Self {
            duration_ms,
            delay_ms: 0,
            curve,
        }
    }

    pub const fn with_delay(mut self, delay_ms: u64) -> Self {
        self.delay_ms = delay_ms;
        self
    }

    /// Wall-clock span of the whole timeline (delay + duration).
    pub fn total(&self) -> Duration {
        Duration::from_millis(self.delay_ms + self.duration_ms)
    }

    /// Eased progress (0..1) for a raw timeline delta (0..1 across [`Self::total`]).
    pub fn progress(&self, raw_delta: f32) -> f32 {
        let total = (self.delay_ms + self.duration_ms) as f32;
        if total <= 0.0 || self.duration_ms == 0 {
            return 1.0;
        }
        let t =
            (raw_delta.clamp(0.0, 1.0) * total - self.delay_ms as f32) / self.duration_ms as f32;
        self.curve.eval(t.clamp(0.0, 1.0))
    }

    /// A oneshot gpui [`Animation`] for this spec (delay folded in).
    /// Wall-clock span honors [`speed_scale`] (measurement knob).
    pub fn animation(&self) -> Animation {
        let spec = *self;
        Animation::new(spec.total().mul_f32(speed_scale())).with_easing(move |d| spec.progress(d))
    }
}

/// Entrances: 0.5s expo-out fade + 4px rise.
pub const FADE_IN: MotionSpec = MotionSpec::new(500, EASE_OUT_EXPO);
/// Quick fade: 0.15s.
pub const FADE_QUICK: MotionSpec = MotionSpec::new(150, EASE);
/// Overlay/panel entrance: 0.2s expo-out.
pub const OVERLAY_FADE: MotionSpec = MotionSpec::new(200, EASE_OUT_EXPO);
/// Popover-in: 0.14s, fade + translateY −2.
pub const MENU_IN: MotionSpec = MotionSpec::new(140, EASE);
/// Popover-out: 0.075s ease-out — starts clearing immediately and finishes
/// briskly so dismissed popovers never linger on screen.
pub const MENU_OUT: MotionSpec = MotionSpec::new(75, EASE_OUT);
/// Dialog-in: 0.18s, fade + 2px rise.
pub const DIALOG_IN: MotionSpec = MotionSpec::new(180, EASE);
/// Sidebar / pane width+height transitions: 200ms ease-out.
pub const RESIZE: MotionSpec = MotionSpec::new(200, EASE_OUT);
/// The composer's height morph between its one-line bar and its multi-row
/// box: 180ms ease-out. Short enough that typing never waits on it, long
/// enough that the timeline's bottom edge glides instead of jumping.
pub const COMPOSER_MORPH: MotionSpec = MotionSpec::new(180, EASE_OUT);
/// Segmented-control thumb travel: 200ms ease-out, the same movement class a
/// region uses when it changes place.
pub const SEGMENT_SLIDE: MotionSpec = MotionSpec::new(200, EASE_OUT);
/// CSS `transition-colors` default: 150ms over [`EASE_TAILWIND`] — the temporal
/// blend every interactive hover wash rides.
pub const HOVER_FADE: MotionSpec = MotionSpec::new(150, EASE_TAILWIND);

// ---------------------------------------------------------------------------
// Element helpers (entrances)
// ---------------------------------------------------------------------------

/// Standard entrance: opacity 0→1 + translateY 4→0 over [`FADE_IN`].
pub fn fade_in<E>(id: impl Into<ElementId>, element: E) -> AnimationElement<E>
where
    E: Styled + IntoElement + 'static,
{
    element.with_animation(id, FADE_IN.animation(), |el, t| {
        el.relative().opacity(t).top(px(4.0 * (1.0 - t)))
    })
}

/// Quick opacity-only fade over [`FADE_QUICK`].
pub fn fade_quick<E>(id: impl Into<ElementId>, element: E) -> AnimationElement<E>
where
    E: Styled + IntoElement + 'static,
{
    element.with_animation(id, FADE_QUICK.animation(), |el, t| el.opacity(t))
}

/// Overlay entrance: opacity 0→1 + translateY 6→0 over [`OVERLAY_FADE`].
///
/// Unlike the in-flow entrances above, this must not force `relative` onto the
/// element: callers pass `absolute inset_0` overlays, and overriding their
/// position would drop the overlay back into normal flow, stacking it below
/// the shell instead of covering it. `top` still animates the rise because
/// absolute elements honor the top inset directly.
pub fn overlay_in<E>(id: impl Into<ElementId>, element: E) -> AnimationElement<E>
where
    E: Styled + IntoElement + 'static,
{
    element.with_animation(id, OVERLAY_FADE.animation(), |el, t| {
        el.opacity(t).top(px(6.0 * (1.0 - t)))
    })
}

/// Popover entrance: fade + translateY −2→0 over [`MENU_IN`].
pub fn menu_in<E>(id: impl Into<ElementId>, element: E) -> AnimationElement<E>
where
    E: Styled + IntoElement + 'static,
{
    element.with_animation(id, MENU_IN.animation(), |el, t| {
        el.relative()
            .opacity(0.3 + 0.7 * t)
            .top(px(-2.0 * (1.0 - t)))
    })
}

/// Dialog entrance over [`DIALOG_IN`] (fade + 2px rise).
pub fn dialog_in<E>(id: impl Into<ElementId>, element: E) -> AnimationElement<E>
where
    E: Styled + IntoElement + 'static,
{
    element.with_animation(id, DIALOG_IN.animation(), |el, t| {
        el.relative().opacity(t).top(px(2.0 * (1.0 - t)))
    })
}

/// Eased exit progress (0..=1) for a popover whose close began at `since`,
/// computed from the wall clock at render time.
///
/// The exit runs off an [`Instant`] rather than a `with_animation` clock: a
/// closing panel is re-rendered by its owner on every frame, and an
/// element-id-keyed animation would replay from 0 if the panel remounted
/// mid-exit. Deriving the progress from the timestamp is monotonic by
/// construction.
pub fn exit_progress(since: Instant) -> f32 {
    let total = MENU_OUT.total().mul_f32(speed_scale()).as_secs_f32();
    let raw = if total <= 0.0 {
        1.0
    } else {
        (since.elapsed().as_secs_f32() / total).clamp(0.0, 1.0)
    };
    MENU_OUT.progress(raw)
}

/// Popover exit: the reverse of [`menu_in`] — fade to 0 + translateY 0→−2 over
/// [`MENU_OUT`]. `t` is the eased progress from [`exit_progress`]; combining it
/// with GPUI's animation `delta` prevents replays on remount while ensuring
/// retained frames and reduced-motion snaps never stall at an earlier `t`.
pub fn menu_out<E>(id: impl Into<ElementId>, t: f32, element: E) -> AnimationElement<E>
where
    E: Styled + IntoElement + 'static,
{
    element.with_animation(id, MENU_OUT.animation(), move |el, delta| {
        let progress = t.max(delta).clamp(0.0, 1.0);
        el.relative()
            .opacity(1.0 - progress)
            .top(px(-2.0 * progress))
    })
}

// ---------------------------------------------------------------------------
// Hover color fades (CSS `transition-colors` parity)
// ---------------------------------------------------------------------------

/// How long a hover-fade entry stays on the clock after its last read. One
/// lease outlives a few missed frames; an unmounted element stops renewing and
/// the entry drops, letting a remount start clean.
const HOVER_LEASE: Duration = Duration::from_millis(400);

/// Maximum number of distinct hover keys retained in [`HoverFades::icon_hosts`]
/// so long-lived scrolling timelines never leak stale icon host registrations.
const MAX_HOVER_ICON_HOSTS: usize = 2_048;

/// Maximum number of simultaneously mounted windows tracked per hover icon key.
const MAX_ICON_HOST_WINDOWS_PER_KEY: usize = 4;

/// Maximum number of distinct hover keys remembered in
/// [`HoverFades::color_fade_keys`].
const MAX_COLOR_FADE_KEYS: usize = 2_048;

/// One element's hover fade: progress runs `origin → target` over
/// [`HOVER_FADE`], re-anchored at `origin` whenever the pointer flips
/// direction mid-flight so the blend is continuous.
///
/// The icon morph runs independently of the ink fade, with its own cooldown.
#[derive(Debug, Clone, Copy)]
struct FadeEntry {
    origin: f32,
    target: f32,
    started: Instant,
    icon: IconHover,
    /// Wall clock at the last read (liveness stamp — see [`HoverFades`]).
    seen: Instant,
    /// The view whose render reads this fade. A flip notifies it, and it is the
    /// view that gets the follow-up frame while the fade is mid-flight.
    owner: EntityId,
    /// True once [`HoverFades::icon_value_at`] reads this entry or an isolated
    /// icon host is registered for the key, keeping follow-up frames running
    /// through the icon transition.
    uses_icon_morph: bool,
    /// True once [`HoverFades::value_at`] / [`hover_t`] reads this key, meaning
    /// the parent owner also animates a color blend alongside any icon host.
    uses_color_fade: bool,
}

impl FadeEntry {
    fn value(&self, now: Instant, duration: Duration) -> f32 {
        let elapsed = now.saturating_duration_since(self.started);
        if duration.is_zero() || elapsed >= duration {
            return self.target;
        }
        let raw = elapsed.as_secs_f32() / duration.as_secs_f32();
        lerp(self.origin, self.target, HOVER_FADE.curve.eval(raw))
    }

    fn fade_settled(&self, now: Instant, fade_duration: Duration) -> bool {
        self.origin == self.target || now.saturating_duration_since(self.started) >= fade_duration
    }

    fn prune(&self, now: Instant, settled: bool) -> bool {
        let cooling_down = self.uses_icon_morph && self.icon.is_cooling_down(now);
        !cooling_down
            && ((settled && self.target == 0.0)
                || now.saturating_duration_since(self.seen) > HOVER_LEASE)
    }
}

/// Per-key hover progress store.
///
/// A main-thread `thread_local` rather than a gpui Global so the free-function
/// element builders can blend colors without threading `cx` through every
/// signature. All access happens on the UI thread (element builders, mouse
/// listeners, the render tail).
///
/// Staleness: an element that unmounts mid-hover never gets its leave event, so
/// entries are stamped with a wall-clock read time and pruned by
/// [`hover_fades_active`] when a full lease passes without a read — a reopened
/// list never inherits a dead entry's wash. Time-based (not frame-counted) so
/// multi-window roots cannot over-advance the counter.
#[derive(Default)]
pub struct HoverFades {
    entries: HashMap<String, FadeEntry>,
    /// Isolated `.cached()` hover-icon host entities keyed by hover key,
    /// storing `(window_id, entity_id, generation)` so main and pop-out windows
    /// mounting the same key route notifications independently.
    icon_hosts: HashMap<String, Vec<(WindowId, EntityId, u64)>>,
    icon_host_generation: u64,
    /// Bounded set of hover keys that read [`hover_t`] / [`Self::value_at`].
    color_fade_keys: HashSet<String>,
    color_fade_order: VecDeque<String>,
}

impl HoverFades {
    fn duration() -> Duration {
        HOVER_FADE.total().mul_f32(speed_scale())
    }

    fn has_icon_host(&self, key: &str) -> bool {
        self.icon_hosts
            .get(key)
            .is_some_and(|hosts| !hosts.is_empty())
    }

    fn record_color_fade_key(&mut self, key: &str) {
        if self.color_fade_keys.contains(key) {
            return;
        }
        while self.color_fade_keys.len() >= MAX_COLOR_FADE_KEYS {
            let Some(evicted) = self.color_fade_order.pop_front() else {
                break;
            };
            self.color_fade_keys.remove(&evicted);
        }
        let owned = key.to_string();
        self.color_fade_order.push_back(owned.clone());
        self.color_fade_keys.insert(owned);
    }

    /// Registers an isolated `.cached()` hover-icon host entity for
    /// `(window_id, key)`, updating an existing entry for the same window in
    /// place and bounding both per-key window slots and total retained keys.
    pub fn register_icon_host(&mut self, window_id: WindowId, key: &str, entity_id: EntityId) {
        self.icon_host_generation = self.icon_host_generation.wrapping_add(1);
        let generation = self.icon_host_generation;
        if let Some(hosts) = self.icon_hosts.get_mut(key) {
            if let Some(slot) = hosts.iter_mut().find(|(w, _, _)| *w == window_id) {
                slot.1 = entity_id;
                slot.2 = generation;
                return;
            }
            if hosts.len() >= MAX_ICON_HOST_WINDOWS_PER_KEY {
                if let Some((oldest_idx, _)) = hosts
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, (_, _, slot_gen))| *slot_gen)
                {
                    hosts[oldest_idx] = (window_id, entity_id, generation);
                }
            } else {
                hosts.push((window_id, entity_id, generation));
            }
            return;
        }
        if self.icon_hosts.len() >= MAX_HOVER_ICON_HOSTS {
            let target_len = MAX_HOVER_ICON_HOSTS.saturating_sub(256);
            let mut key_ages: Vec<(u64, String)> = self
                .icon_hosts
                .iter()
                .map(|(k, hosts)| {
                    let newest = hosts
                        .iter()
                        .map(|(_, _, slot_gen)| *slot_gen)
                        .max()
                        .unwrap_or(0);
                    (newest, k.clone())
                })
                .collect();
            key_ages.sort_unstable_by_key(|(slot_gen, _)| *slot_gen);
            let remove_count = self.icon_hosts.len().saturating_sub(target_len).max(1);
            for (_, old_key) in key_ages.into_iter().take(remove_count) {
                self.icon_hosts.remove(&old_key);
            }
        }
        self.icon_hosts
            .insert(key.to_string(), vec![(window_id, entity_id, generation)]);
    }

    /// Returns the isolated icon host registered for `(window_id, key)`, if any.
    pub fn icon_host_for_window(&self, window_id: WindowId, key: &str) -> Option<EntityId> {
        self.icon_hosts
            .get(key)?
            .iter()
            .find(|(w, _, _)| *w == window_id)
            .map(|(_, id, _)| *id)
    }

    /// Whether `key` has been read via [`hover_t`] / [`Self::value_at`].
    pub fn uses_color_fade(&self, key: &str) -> bool {
        self.color_fade_keys.contains(key)
            || self
                .entries
                .get(key)
                .is_some_and(|entry| entry.uses_color_fade)
    }

    /// Resolves which view entities should be notified on a hover edge for
    /// `(window_id, key)`:
    /// - Pure-icon key with a registered host: ONLY the icon host.
    /// - Dual-use key (`hover_t` + `icon_hover_t`): both `owner` and the icon
    ///   host (deduped).
    /// - Unregistered key: `owner`.
    pub fn notify_targets_for_window(
        &self,
        window_id: WindowId,
        key: &str,
        owner: EntityId,
    ) -> [Option<EntityId>; 2] {
        let icon_id = self.icon_host_for_window(window_id, key);
        let uses_color_fade = self.uses_color_fade(key);
        match icon_id {
            Some(icon_id) if !uses_color_fade => [Some(icon_id), None],
            Some(icon_id) if icon_id == owner => [Some(owner), None],
            Some(icon_id) => [Some(owner), Some(icon_id)],
            None => [Some(owner), None],
        }
    }

    /// Pointer entered (`hovered`) or left the element behind `key`. Reduced
    /// motion snaps ink to the endpoint and leaves the glyph at rest.
    pub fn set_at(
        &mut self,
        key: &str,
        hovered: bool,
        reduced: bool,
        owner: EntityId,
        now: Instant,
    ) {
        let target = if hovered { 1.0 } else { 0.0 };
        let duration = Self::duration();
        let existing = self.entries.get(key).copied();
        if target == 0.0 && existing.is_none() {
            return; // never-hovered element reporting a leave — nothing to do
        }
        let current = existing.map(|e| e.value(now, duration)).unwrap_or(0.0);
        let uses_icon_morph =
            existing.is_some_and(|e| e.uses_icon_morph) || self.has_icon_host(key);
        let uses_color_fade =
            existing.is_some_and(|e| e.uses_color_fade) || self.color_fade_keys.contains(key);
        let mut icon = existing.map_or_else(IconHover::default, |entry| entry.icon);
        icon.set_hover(hovered, reduced, now, MORPH_DURATION.mul_f32(speed_scale()));
        let origin = if reduced { target } else { current };

        self.entries.insert(
            key.to_string(),
            FadeEntry {
                origin,
                target,
                started: now,
                icon,
                seen: now,
                owner,
                uses_icon_morph,
                uses_color_fade,
            },
        );
    }

    /// Records a hover flip for `(window_id, key)` and returns the routed
    /// notification targets (pure-icon host vs dual owner + host vs owner).
    pub fn set_for_window_at(
        &mut self,
        window_id: WindowId,
        key: &str,
        hovered: bool,
        reduced: bool,
        owner: EntityId,
        now: Instant,
    ) -> [Option<EntityId>; 2] {
        self.set_at(key, hovered, reduced, owner, now);
        self.notify_targets_for_window(window_id, key, owner)
    }

    /// Hover progress (0..1) for `key` at `now`; stamps liveness and marks
    /// `key` as using a parent color fade.
    pub fn value_at(&mut self, key: &str, now: Instant) -> f32 {
        self.record_color_fade_key(key);
        match self.entries.get_mut(key) {
            Some(entry) => {
                entry.seen = now;
                entry.uses_color_fade = true;
                entry.value(now, Self::duration())
            }
            None => 0.0,
        }
    }

    /// Linear hover progress (0..1) over [`MORPH_DURATION`] for `key` at
    /// `now`; stamps liveness and extends frame scheduling to the icon morph
    /// span.
    pub fn icon_value_at(&mut self, key: &str, now: Instant) -> f32 {
        match self.entries.get_mut(key) {
            Some(entry) => {
                entry.seen = now;
                entry.uses_icon_morph = true;
                entry.icon.progress(now)
            }
            None => 0.0,
        }
    }

    /// Whether `key` currently has an active hovered target (`target == 1.0`).
    pub fn hover_target_active(&self, key: &str) -> bool {
        self.entries
            .get(key)
            .is_some_and(|entry| entry.target > 0.5)
    }

    /// Per-icon-host frame check: returns `true` while the icon morph for `key`
    /// is mid-flight so the isolated host requests its own next frame, and
    /// prunes settled rest entries once their cooldown elapses.
    pub fn tick_icon_host_at(&mut self, _window_id: WindowId, key: &str, now: Instant) -> bool {
        let duration = Self::duration();
        let Some(entry) = self.entries.get(key).copied() else {
            return false;
        };
        if entry.icon.is_animating(now) {
            return true;
        }
        let fade_settled = entry.fade_settled(now, duration);
        if entry.target == 0.0 && fade_settled && !entry.icon.is_cooling_down(now) {
            self.entries.remove(key);
        }
        false
    }

    /// Once-per-frame bookkeeping (call exactly once per frame from the window
    /// root): prune entries that settled back to rest or went a full lease
    /// unread (unmounted), and hand every owner whose fade is still mid-flight
    /// to `schedule` so it can request its next frame.
    pub fn tick_at(&mut self, now: Instant, mut schedule: impl FnMut(EntityId)) {
        let duration = Self::duration();
        let mut active: Vec<EntityId> = Vec::new();
        let icon_hosts = &self.icon_hosts;
        self.entries.retain(|key, entry| {
            let has_icon_host = icon_hosts.get(key).is_some_and(|hosts| !hosts.is_empty());
            let fade_settled = entry.fade_settled(now, duration);
            let icon_animating = entry.icon.is_animating(now);
            if has_icon_host {
                let cooling_down = entry.icon.is_cooling_down(now);
                if !cooling_down && entry.target == 0.0 && fade_settled && !icon_animating {
                    return false;
                }
                if entry.uses_color_fade && !fade_settled && !active.contains(&entry.owner) {
                    active.push(entry.owner);
                }
                return true;
            }
            let settled = fade_settled && (!entry.uses_icon_morph || !icon_animating);
            if entry.prune(now, settled) {
                return false;
            }
            if !settled && !active.contains(&entry.owner) {
                active.push(entry.owner);
            }
            true
        });
        for owner in active {
            schedule(owner);
        }
    }

    /// Per-owner twin of [`Self::tick_at`]: advances and prunes only `owner`'s
    /// hover fades so an isolated or spliced view keeps its blends running even
    /// when the window root does not re-render.
    pub fn tick_owner_at(
        &mut self,
        owner: EntityId,
        now: Instant,
        mut schedule: impl FnMut(EntityId),
    ) {
        let duration = Self::duration();
        let mut active = false;
        let icon_hosts = &self.icon_hosts;
        self.entries.retain(|key, entry| {
            if entry.owner != owner {
                return true;
            }
            let has_icon_host = icon_hosts.get(key).is_some_and(|hosts| !hosts.is_empty());
            let fade_settled = entry.fade_settled(now, duration);
            let icon_animating = entry.icon.is_animating(now);
            if has_icon_host {
                let cooling_down = entry.icon.is_cooling_down(now);
                if !cooling_down && entry.target == 0.0 && fade_settled && !icon_animating {
                    return false;
                }
                if entry.uses_color_fade && !fade_settled {
                    active = true;
                }
                return true;
            }
            let settled = fade_settled && (!entry.uses_icon_morph || !icon_animating);
            if entry.prune(now, settled) {
                return false;
            }
            if !settled {
                active = true;
            }
            true
        });
        if active {
            schedule(owner);
        }
    }
}

thread_local! {
    static HOVER_FADES: RefCell<HoverFades> = RefCell::new(HoverFades::default());
}

thread_local! {
    /// The view a render pass is building on behalf of.
    ///
    /// The workbench renders its sidebar and timeline through child host views
    /// (`SidebarView`, `TimelineView`) so those subtrees keep their own render
    /// boundary. A host pushes its entity id here while it renders the
    /// workbench's state, so every hover fade created inside that subtree is
    /// owned by the host — a sidebar hover notifies the sidebar alone instead of
    /// rebuilding the whole workbench. Nested scopes restore the previous owner.
    static HOVER_OWNER_SCOPE: Cell<Option<EntityId>> = const { Cell::new(None) };
}

/// Runs `build` with `owner` as the hover-fade owner for every
/// [`hover_listener`] built inside it. Used by the host views that render the
/// workbench's state on the workbench's behalf.
pub fn with_hover_owner<R>(owner: EntityId, build: impl FnOnce() -> R) -> R {
    let previous = HOVER_OWNER_SCOPE.with(|scope| scope.replace(Some(owner)));
    let result = build();
    HOVER_OWNER_SCOPE.with(|scope| scope.set(previous));
    result
}

/// The host view that currently owns the render pass, if any.
fn scoped_hover_owner() -> Option<EntityId> {
    HOVER_OWNER_SCOPE.with(Cell::get)
}

/// Resolves the active hover owner during a render pass, preferring an active
/// [`with_hover_owner`] host scope over `fallback`.
pub fn resolve_hover_owner(fallback: EntityId) -> EntityId {
    scoped_hover_owner().unwrap_or(fallback)
}

/// Stable store key for an element's hover fade. Namespaced by caller so the
/// global store cannot collide across surfaces.
pub fn hover_key(namespace: &str, id: impl std::fmt::Display) -> String {
    format!("{namespace}:{id}")
}

/// Hover progress (0..1) for `key` this frame.
pub fn hover_t(key: &str) -> f32 {
    HOVER_FADES.with(|fades| fades.borrow_mut().value_at(key, Instant::now()))
}

/// Linear hover morph progress (0..1) over [`MORPH_DURATION`] for `key`.
pub fn icon_hover_t(key: &str) -> f32 {
    HOVER_FADES.with(|fades| fades.borrow_mut().icon_value_at(key, Instant::now()))
}

/// Whether `key` currently has an active hovered target (`target == 1.0`).
pub fn hover_target_active(key: &str) -> bool {
    HOVER_FADES.with(|fades| fades.borrow().hover_target_active(key))
}

/// Registers an isolated `.cached()` hover-icon host entity for `(window_id, key)`.
pub fn register_hover_icon_host(window_id: WindowId, key: &str, entity_id: EntityId) {
    HOVER_FADES.with(|fades| {
        fades
            .borrow_mut()
            .register_icon_host(window_id, key, entity_id);
    });
}

/// Schedules the next frame for an isolated hover-icon host entity while its
/// icon morph is mid-flight.
pub fn schedule_icon_hover_frame(
    window_id: WindowId,
    key: &str,
    icon_entity: EntityId,
    window: &mut Window,
) {
    let active = HOVER_FADES.with(|fades| {
        fades
            .borrow_mut()
            .tick_icon_host_at(window_id, key, Instant::now())
    });
    if active {
        window.on_next_frame(move |_, cx| cx.notify(icon_entity));
    }
}

/// Record a hover flip for `key` (reduced motion snaps). `owner` is the view
/// whose render reads the fade; it is the one notified when the blend must
/// advance.
pub fn set_hover(key: &str, hovered: bool, reduced: bool, owner: EntityId) {
    HOVER_FADES.with(|fades| {
        fades
            .borrow_mut()
            .set_at(key, hovered, reduced, owner, Instant::now())
    });
}

/// Notifies the registered hover-icon host for `(window_id, key)`, if any.
/// Used by custom `.on_hover` listeners that call [`set_hover`] directly
/// alongside extra hover side effects.
pub fn notify_hover_icon_host(window_id: WindowId, key: &str, cx: &mut App) {
    let icon_id = HOVER_FADES.with(|fades| fades.borrow().icon_host_for_window(window_id, key));
    if let Some(icon_id) = icon_id {
        cx.notify(icon_id);
    }
}

/// An `.on_hover` listener driving the fade for `key` — pair with
/// [`hover_t`]/[`hover_blend`] reads of the same key in the same element.
///
/// `owner` is the view being rendered when the listener is built (normally
/// `cx.entity_id()`): pure-icon keys registered via [`register_hover_icon_host`]
/// notify ONLY their isolated `.cached()` icon host, dual-use keys notify both
/// `owner` and the icon host, and plain color fades notify `owner`.
pub fn hover_listener(
    owner: EntityId,
    key: impl Into<SharedString>,
) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
    let key = key.into();
    // Resolve the owner now, not in the listener: a host view sets the scope
    // only for the duration of its render, and the flip arrives later during
    // event dispatch, when no scope is active.
    let owner = scoped_hover_owner().unwrap_or(owner);
    move |hovered, window, cx| {
        let targets = HOVER_FADES.with(|fades| {
            fades.borrow_mut().set_for_window_at(
                window.window_handle().window_id(),
                &key,
                *hovered,
                cx.reduce_motion(),
                owner,
                Instant::now(),
            )
        });
        // Event-dispatch context: `request_animation_frame` is draw-phase-only,
        // and `Window::refresh` would defeat every `.cached()` subtree.
        for target in targets.into_iter().flatten() {
            cx.notify(target);
        }
    }
}

/// Frame-drive hook: call ONCE per frame (the window root render). Schedules a
/// follow-up frame for every view that still has a hover fade or sliding hover
/// track mid-flight, so each blend advances inside its own (possibly cached)
/// view instead of re-rendering the whole window.
pub fn schedule_hover_frames(window: &mut Window) {
    let now = Instant::now();
    let mut owners: Vec<EntityId> = Vec::new();
    HOVER_FADES.with(|fades| {
        fades.borrow_mut().tick_at(now, |owner| {
            if !owners.contains(&owner) {
                owners.push(owner);
            }
        });
    });
    HOVER_TRACKS.with(|tracks| {
        tracks.borrow_mut().tick_at(now, |owner| {
            if !owners.contains(&owner) {
                owners.push(owner);
            }
        });
    });
    for owner in owners {
        window.on_next_frame(move |_, cx| cx.notify(owner));
    }
}

/// Per-view hover frame drive: call from an isolated host view's `render`
/// (`SidebarView`, `TimelineView`, `TimelineSurfaceView`, etc.) so its blends
/// advance even when `VibexWorkbench` is retained or spliced without running
/// `VibexWorkbench::render`.
pub fn schedule_hover_frames_for(owner: EntityId, window: &mut Window) {
    let now = Instant::now();
    let mut active = false;
    HOVER_FADES.with(|fades| {
        fades.borrow_mut().tick_owner_at(owner, now, |_| {
            active = true;
        });
    });
    HOVER_TRACKS.with(|tracks| {
        tracks.borrow_mut().tick_owner_at(owner, now, |_| {
            active = true;
        });
    });
    if active {
        window.on_next_frame(move |_, cx| cx.notify(owner));
    }
}

// ---------------------------------------------------------------------------
// Sliding hover track (shared follow-and-glide highlight for vertical lists)
// ---------------------------------------------------------------------------

/// Duration for sliding the shared hover highlight between rows.
pub const HOVER_TRACK_SLIDE_DURATION: Duration = Duration::from_millis(180);

/// Duration for fading the shared hover highlight in or out.
pub const HOVER_TRACK_FADE_DURATION: Duration = Duration::from_millis(160);

/// Short grace window while crossing narrow inter-row gaps inside a hovered
/// container so the highlight stays steady instead of flickering.
const HOVER_TRACK_GAP_GRACE: Duration = Duration::from_millis(48);

/// Unread track lease before eviction.
const HOVER_TRACK_LEASE: Duration = Duration::from_millis(2_000);

/// Animated rectangle (window-space logical pixels) for a sliding hover pill.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HoverTrackRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub radius: f32,
}

impl HoverTrackRect {
    fn from_bounds(bounds: Bounds<Pixels>, radius: f32) -> Self {
        Self {
            x: f32::from(bounds.origin.x),
            y: f32::from(bounds.origin.y),
            width: f32::from(bounds.size.width),
            height: f32::from(bounds.size.height),
            radius,
        }
    }

    fn lerp(self, other: Self, t: f32) -> Self {
        Self {
            x: lerp(self.x, other.x, t),
            y: lerp(self.y, other.y, t),
            width: lerp(self.width, other.width, t),
            height: lerp(self.height, other.height, t),
            radius: lerp(self.radius, other.radius, t),
        }
    }

    fn to_bounds(self) -> Bounds<Pixels> {
        Bounds::new(
            point(px(self.x), px(self.y)),
            size(px(self.width.max(0.0)), px(self.height.max(0.0))),
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct KnownHoverTrackRow {
    rect: HoverTrackRect,
    owns_fill: bool,
    epoch: u64,
}

#[derive(Debug, Clone)]
struct HoverTrackEntry {
    owner: EntityId,
    backdrop_owner: Option<EntityId>,
    active_row: Option<String>,
    focus_row: Option<(String, bool)>,
    rest_row: Option<(String, bool)>,
    container_hovered: bool,
    in_zone: bool,
    owns_fill: bool,
    snap_next_rect: bool,
    leave_grace_since: Option<Instant>,
    rect_row: Option<String>,
    rect_from: Option<HoverTrackRect>,
    rect_to: Option<HoverTrackRect>,
    rect_started: Instant,
    opacity_from: f32,
    opacity_to: f32,
    opacity_started: Instant,
    reduced: bool,
    frame_epoch: u64,
    measured_epoch: u64,
    rows_epoch: u64,
    decoupled_rows: bool,
    known_rows: HashMap<String, KnownHoverTrackRow>,
    frame_scheduled: bool,
    seen: Instant,
}

impl HoverTrackEntry {
    fn new(owner: EntityId, now: Instant) -> Self {
        Self {
            owner,
            backdrop_owner: None,
            active_row: None,
            focus_row: None,
            rest_row: None,
            container_hovered: false,
            in_zone: false,
            owns_fill: false,
            snap_next_rect: true,
            leave_grace_since: None,
            rect_row: None,
            rect_from: None,
            rect_to: None,
            rect_started: now,
            opacity_from: 0.0,
            opacity_to: 0.0,
            opacity_started: now,
            reduced: false,
            frame_epoch: 0,
            measured_epoch: 0,
            rows_epoch: 0,
            decoupled_rows: false,
            known_rows: HashMap::new(),
            frame_scheduled: false,
            seen: now,
        }
    }

    fn fallback_row(&self) -> Option<(&str, bool)> {
        self.focus_row
            .as_ref()
            .or(self.rest_row.as_ref())
            .map(|(key, owns_fill)| (key.as_str(), *owns_fill))
    }

    fn settle_to_fallback(&mut self, reduced: bool, now: Instant) {
        if let Some((fallback_key, owns_fill)) = self
            .fallback_row()
            .map(|(key, owns)| (key.to_string(), owns))
        {
            self.active_row = Some(fallback_key.clone());
            self.in_zone = true;
            self.owns_fill = owns_fill;
            let target_opacity = if owns_fill { 0.0 } else { 1.0 };
            self.set_opacity_target(target_opacity, reduced, now);
            if let Some(known) = self.known_rows.get(&fallback_key).copied()
                && (!self.decoupled_rows || known.epoch == self.rows_epoch)
            {
                self.apply_row_bounds(&fallback_key, known.rect, owns_fill, reduced, now);
            }
        } else {
            self.active_row = None;
            self.in_zone = false;
            self.set_opacity_target(0.0, reduced, now);
        }
    }

    fn target_owner(&self) -> EntityId {
        self.backdrop_owner.unwrap_or(self.owner)
    }

    fn apply_row_bounds(
        &mut self,
        row_key: &str,
        rect: HoverTrackRect,
        owns_fill: bool,
        reduced: bool,
        now: Instant,
    ) {
        self.measured_epoch = if self.decoupled_rows {
            self.rows_epoch
        } else {
            self.frame_epoch
        };
        self.reduced = reduced;
        self.seen = now;

        if self.owns_fill != owns_fill {
            self.owns_fill = owns_fill;
            if self.in_zone && self.leave_grace_since.is_none() {
                let target = if owns_fill { 0.0 } else { 1.0 };
                self.set_opacity_target(target, reduced, now);
            }
        }

        let same_row = self.rect_row.as_deref() == Some(row_key);
        if same_row {
            if self.snap_next_rect || reduced {
                self.rect_from = Some(rect);
                self.rect_to = Some(rect);
                self.rect_started = now;
                self.snap_next_rect = false;
                return;
            }
            // Same row shifted by scroll or resize: follow immediately without
            // restarting a slide transition.
            if let Some(prev_to) = self.rect_to
                && prev_to != rect
            {
                let dx = rect.x - prev_to.x;
                let dy = rect.y - prev_to.y;
                if let Some(from) = self.rect_from.as_mut() {
                    from.x += dx;
                    from.y += dy;
                    from.width = rect.width;
                    from.height = rect.height;
                    from.radius = rect.radius;
                }
                self.rect_to = Some(rect);
            }
            return;
        }

        if self.snap_next_rect || reduced || self.rect_to.is_none() {
            self.rect_from = Some(rect);
            self.rect_to = Some(rect);
            self.rect_started = now;
            self.snap_next_rect = false;
        } else {
            let current = self.sample_rect(now).unwrap_or(rect);
            self.rect_from = Some(current);
            self.rect_to = Some(rect);
            self.rect_started = now;
        }
        self.rect_row = Some(row_key.to_string());
    }

    fn slide_duration() -> Duration {
        HOVER_TRACK_SLIDE_DURATION.mul_f32(speed_scale())
    }

    fn fade_duration() -> Duration {
        HOVER_TRACK_FADE_DURATION.mul_f32(speed_scale())
    }

    fn sample_opacity(&self, now: Instant) -> f32 {
        let duration = Self::fade_duration();
        let elapsed = now.saturating_duration_since(self.opacity_started);
        if self.reduced || duration.is_zero() || elapsed >= duration {
            return self.opacity_to;
        }
        let raw = elapsed.as_secs_f32() / duration.as_secs_f32();
        lerp(self.opacity_from, self.opacity_to, EASE_OUT.eval(raw))
    }

    fn sample_rect(&self, now: Instant) -> Option<HoverTrackRect> {
        let to = self.rect_to?;
        let from = self.rect_from.unwrap_or(to);
        let duration = Self::slide_duration();
        let elapsed = now.saturating_duration_since(self.rect_started);
        if self.reduced || from == to || duration.is_zero() || elapsed >= duration {
            return Some(to);
        }
        let raw = elapsed.as_secs_f32() / duration.as_secs_f32();
        Some(from.lerp(to, EASE_OUT_EXPO.eval(raw)))
    }

    fn set_opacity_target(&mut self, target: f32, reduced: bool, now: Instant) {
        self.reduced = reduced;
        if (self.opacity_to - target).abs() < 1e-4
            && (!reduced || (self.opacity_from - target).abs() < 1e-4)
        {
            return;
        }
        let current = self.sample_opacity(now);
        self.opacity_from = if reduced { target } else { current };
        self.opacity_to = target;
        self.opacity_started = now;
    }

    fn expire_grace(&mut self, now: Instant) {
        if let Some(since) = self.leave_grace_since
            && now.saturating_duration_since(since) >= HOVER_TRACK_GAP_GRACE
        {
            self.leave_grace_since = None;
            self.settle_to_fallback(self.reduced, now);
        }
    }

    fn rect_settled(&self, now: Instant) -> bool {
        if self.reduced {
            return true;
        }
        match (self.rect_from, self.rect_to) {
            (Some(from), Some(to)) => {
                from == to
                    || now.saturating_duration_since(self.rect_started) >= Self::slide_duration()
            }
            _ => true,
        }
    }

    fn opacity_settled(&self, now: Instant) -> bool {
        self.reduced
            || (self.opacity_from - self.opacity_to).abs() < 1e-4
            || now.saturating_duration_since(self.opacity_started) >= Self::fade_duration()
    }

    fn is_animating(&self, now: Instant) -> bool {
        self.leave_grace_since.is_some() || !self.rect_settled(now) || !self.opacity_settled(now)
    }

    fn is_idle_at_rest(&self, now: Instant) -> bool {
        !self.in_zone
            && !self.container_hovered
            && self.active_row.is_none()
            && self.leave_grace_since.is_none()
            && self.opacity_to == 0.0
            && self.opacity_settled(now)
    }
}

/// One frame's sampled sliding hover pill geometry and next-frame notification.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HoverTrackPaintSample {
    pub painted: Option<(HoverTrackRect, f32)>,
    pub next_owner: Option<EntityId>,
}

/// Per-container sliding hover highlight store.
///
/// Mirrors [`HoverFades`]: lives in a main-thread `thread_local` so element
/// builders and read-only windowed row prepaints can participate without
/// mutating workbench entities or breaking `gpui-fast` caches.
#[derive(Default)]
pub struct HoverTracks {
    entries: HashMap<String, HoverTrackEntry>,
}

impl HoverTracks {
    /// Pins a dedicated lightweight backdrop view as the sole notification
    /// owner for `track` and enables decoupled row-bounds caching so hover
    /// transitions glide without rebuilding the surrounding list view.
    pub fn register_backdrop_owner_at(
        &mut self,
        track: &str,
        backdrop_owner: EntityId,
        now: Instant,
    ) {
        let entry = self
            .entries
            .entry(track.to_string())
            .or_insert_with(|| HoverTrackEntry::new(backdrop_owner, now));
        entry.backdrop_owner = Some(backdrop_owner);
        entry.decoupled_rows = true;
        entry.seen = now;
    }

    /// Marks the start of a row-list prepaint pass for a decoupled track so
    /// row bounds recorded during this pass belong to a fresh `rows_epoch`.
    pub fn begin_rows_frame_at(
        &mut self,
        track: &str,
        owner: EntityId,
        reduced: bool,
        now: Instant,
    ) {
        let entry = self
            .entries
            .entry(track.to_string())
            .or_insert_with(|| HoverTrackEntry::new(owner, now));
        entry.decoupled_rows = true;
        entry.rows_epoch = entry.rows_epoch.wrapping_add(1);
        if entry.rows_epoch == 0 {
            entry.rows_epoch = 1;
        }
        entry.reduced = reduced;
        entry.seen = now;
    }

    pub fn set_container_hovered_at(
        &mut self,
        track: &str,
        hovered: bool,
        reduced: bool,
        owner: EntityId,
        now: Instant,
    ) -> Option<EntityId> {
        if hovered {
            let entry = self
                .entries
                .entry(track.to_string())
                .or_insert_with(|| HoverTrackEntry::new(owner, now));
            entry.owner = owner;
            entry.container_hovered = true;
            entry.reduced = reduced;
            entry.seen = now;
            return None;
        }
        let entry = self.entries.get_mut(track)?;
        entry.owner = owner;
        entry.container_hovered = false;
        entry.leave_grace_since = None;
        entry.frame_scheduled = false;
        entry.seen = now;
        entry.settle_to_fallback(reduced, now);
        Some(entry.target_owner())
    }

    /// Moves the gliding highlight to `row_key` in response to keyboard focus
    /// (for example arrow-key navigation in lists, menus, and pickers).
    pub fn focus_row_at(
        &mut self,
        track: &str,
        row_key: &str,
        owns_fill: bool,
        reduced: bool,
        owner: EntityId,
        now: Instant,
    ) -> EntityId {
        let entry = self
            .entries
            .entry(track.to_string())
            .or_insert_with(|| HoverTrackEntry::new(owner, now));
        let was_in_zone = entry.in_zone;
        entry.owner = owner;
        entry.focus_row = Some((row_key.to_string(), owns_fill));
        entry.leave_grace_since = None;
        entry.active_row = Some(row_key.to_string());
        entry.in_zone = true;
        entry.owns_fill = owns_fill;
        entry.reduced = reduced;
        entry.frame_scheduled = false;
        entry.seen = now;
        if !was_in_zone || reduced {
            entry.snap_next_rect = true;
        }
        let target_opacity = if owns_fill { 0.0 } else { 1.0 };
        entry.set_opacity_target(target_opacity, reduced, now);
        if let Some(known) = entry.known_rows.get(row_key).copied()
            && (!entry.decoupled_rows || known.epoch == entry.rows_epoch)
        {
            entry.apply_row_bounds(row_key, known.rect, owns_fill, reduced, now);
        }
        entry.target_owner()
    }

    /// Clears keyboard focus on `row_key`, returning the highlight to the rest
    /// row (when set) or fading out while the pointer is outside the list.
    pub fn blur_row_at(
        &mut self,
        track: &str,
        row_key: &str,
        reduced: bool,
        owner: EntityId,
        now: Instant,
    ) -> Option<EntityId> {
        let entry = self.entries.get_mut(track)?;
        if entry
            .focus_row
            .as_ref()
            .is_some_and(|(key, _)| key == row_key)
        {
            entry.focus_row = None;
        }
        if entry.container_hovered || entry.active_row.as_deref() != Some(row_key) {
            return None;
        }
        entry.owner = owner;
        entry.reduced = reduced;
        entry.frame_scheduled = false;
        entry.seen = now;
        entry.settle_to_fallback(reduced, now);
        Some(entry.target_owner())
    }

    /// Sets the resting row that the glide fill settles onto while neither the
    /// pointer nor keyboard focus targets another row (e.g. an open menu's
    /// currently chosen option).
    pub fn set_rest_row_at(
        &mut self,
        track: &str,
        rest_row: Option<(&str, bool)>,
        reduced: bool,
        owner: EntityId,
        now: Instant,
    ) -> Option<EntityId> {
        let entry = self
            .entries
            .entry(track.to_string())
            .or_insert_with(|| HoverTrackEntry::new(owner, now));
        entry.owner = owner;
        entry.reduced = reduced;
        entry.seen = now;
        let next = rest_row.map(|(k, owns)| (k.to_string(), owns));
        if entry.rest_row == next {
            return None;
        }
        entry.rest_row = next;
        if !entry.container_hovered && entry.focus_row.is_none() {
            entry.frame_scheduled = false;
            entry.settle_to_fallback(reduced, now);
            return Some(entry.target_owner());
        }
        None
    }

    pub fn enter_row_at(
        &mut self,
        track: &str,
        row_key: &str,
        owns_fill: bool,
        reduced: bool,
        owner: EntityId,
        now: Instant,
    ) -> EntityId {
        let entry = self
            .entries
            .entry(track.to_string())
            .or_insert_with(|| HoverTrackEntry::new(owner, now));
        entry.expire_grace(now);
        let was_in_zone = entry.in_zone;
        entry.owner = owner;
        entry.container_hovered = true;
        entry.leave_grace_since = None;
        entry.active_row = Some(row_key.to_string());
        entry.in_zone = true;
        entry.owns_fill = owns_fill;
        entry.reduced = reduced;
        entry.frame_scheduled = false;
        entry.seen = now;
        if !was_in_zone || reduced {
            entry.snap_next_rect = true;
        }
        let target_opacity = if owns_fill { 0.0 } else { 1.0 };
        entry.set_opacity_target(target_opacity, reduced, now);
        if entry.decoupled_rows
            && let Some(known) = entry.known_rows.get(row_key).copied()
            && known.epoch == entry.rows_epoch
        {
            entry.apply_row_bounds(row_key, known.rect, owns_fill, reduced, now);
        }
        entry.target_owner()
    }

    pub fn leave_row_at(
        &mut self,
        track: &str,
        row_key: &str,
        reduced: bool,
        owner: EntityId,
        now: Instant,
    ) -> Option<EntityId> {
        let entry = self.entries.get_mut(track)?;
        if entry.active_row.as_deref() != Some(row_key) {
            return None;
        }
        entry.owner = owner;
        entry.reduced = reduced;
        entry.frame_scheduled = false;
        entry.seen = now;
        if entry.container_hovered {
            entry.leave_grace_since = Some(now);
        } else {
            entry.leave_grace_since = None;
            entry.settle_to_fallback(reduced, now);
        }
        Some(entry.target_owner())
    }

    pub fn begin_frame_at(&mut self, track: &str, reduced: bool, now: Instant) {
        if let Some(entry) = self.entries.get_mut(track) {
            if !entry.decoupled_rows {
                entry.frame_epoch = entry.frame_epoch.wrapping_add(1);
            }
            entry.frame_scheduled = false;
            entry.reduced = reduced;
            entry.seen = now;
        }
    }

    pub fn record_row_bounds_at(
        &mut self,
        track: &str,
        row_key: &str,
        rect: HoverTrackRect,
        owns_fill: bool,
        reduced: bool,
        now: Instant,
    ) {
        let Some(entry) = self.entries.get_mut(track) else {
            return;
        };
        if entry.decoupled_rows || entry.focus_row.is_some() || entry.rest_row.is_some() {
            entry.known_rows.insert(
                row_key.to_string(),
                KnownHoverTrackRow {
                    rect,
                    owns_fill,
                    epoch: entry.rows_epoch,
                },
            );
        }
        if entry.active_row.as_deref() != Some(row_key) {
            return;
        }
        entry.apply_row_bounds(row_key, rect, owns_fill, reduced, now);
    }

    /// Resolves `(rect, opacity, keep_animating_owner)` for painting `track`.
    pub fn sample_paint_at(
        &mut self,
        track: &str,
        suppressed: bool,
        now: Instant,
    ) -> Option<HoverTrackPaintSample> {
        let entry = self.entries.get_mut(track)?;
        entry.seen = now;
        entry.expire_grace(now);

        if entry.decoupled_rows && entry.rows_epoch != 0 {
            let current_epoch = entry.rows_epoch;
            entry.known_rows.retain(|_, row| row.epoch == current_epoch);
        }

        // If the hovered row was unmounted or scrolled out of a windowed run
        // without reporting prepaint on the latest row-list pass, fade out
        // cleanly rather than painting a ghost rectangle.
        let missing_active_row = if entry.decoupled_rows {
            entry.rows_epoch != 0
                && entry
                    .active_row
                    .as_deref()
                    .is_some_and(|key| !entry.known_rows.contains_key(key))
        } else {
            entry.active_row.is_some()
                && entry.frame_epoch != 0
                && entry.measured_epoch != entry.frame_epoch
        };
        if missing_active_row {
            entry.active_row = None;
            entry.leave_grace_since = None;
            entry.in_zone = false;
            entry.set_opacity_target(0.0, entry.reduced, now);
        }

        let next_owner = if entry.is_animating(now) && !entry.frame_scheduled {
            entry.frame_scheduled = true;
            Some(entry.target_owner())
        } else {
            None
        };
        if suppressed {
            return Some(HoverTrackPaintSample {
                painted: None,
                next_owner,
            });
        }
        let opacity = entry.sample_opacity(now);
        let painted = if opacity > 0.002 {
            entry.sample_rect(now).map(|rect| (rect, opacity))
        } else {
            None
        };
        Some(HoverTrackPaintSample {
            painted,
            next_owner,
        })
    }

    pub fn tick_at(&mut self, now: Instant, mut schedule: impl FnMut(EntityId)) {
        let mut active: Vec<EntityId> = Vec::new();
        self.entries.retain(|_, entry| {
            entry.expire_grace(now);
            if !entry.decoupled_rows
                && now.saturating_duration_since(entry.seen) > HOVER_TRACK_LEASE
            {
                return false;
            }
            let target = entry.target_owner();
            if entry.is_animating(now) && !entry.frame_scheduled {
                entry.frame_scheduled = true;
                if !active.contains(&target) {
                    active.push(target);
                }
            }
            entry.decoupled_rows || !entry.is_idle_at_rest(now)
        });
        for owner in active {
            schedule(owner);
        }
    }

    pub fn tick_owner_at(
        &mut self,
        owner: EntityId,
        now: Instant,
        mut schedule: impl FnMut(EntityId),
    ) {
        let mut active = false;
        self.entries.retain(|_, entry| {
            let target = entry.target_owner();
            if target != owner {
                return true;
            }
            entry.expire_grace(now);
            if !entry.decoupled_rows
                && now.saturating_duration_since(entry.seen) > HOVER_TRACK_LEASE
            {
                return false;
            }
            if entry.is_animating(now) && !entry.frame_scheduled {
                entry.frame_scheduled = true;
                active = true;
            }
            entry.decoupled_rows || !entry.is_idle_at_rest(now)
        });
        if active {
            schedule(owner);
        }
    }
}

thread_local! {
    static HOVER_TRACKS: RefCell<HoverTracks> = RefCell::new(HoverTracks::default());
}

/// Container `.on_hover` listener for a sliding hover track: leaving the
/// container immediately fades the highlight out in place.
pub fn hover_track_container_listener(
    owner: EntityId,
    track_id: impl Into<SharedString>,
) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
    let track_id = track_id.into();
    let owner = scoped_hover_owner().unwrap_or(owner);
    move |hovered, _window, cx| {
        let notify = HOVER_TRACKS.with(|tracks| {
            tracks.borrow_mut().set_container_hovered_at(
                &track_id,
                *hovered,
                cx.reduce_motion(),
                owner,
                Instant::now(),
            )
        });
        if let Some(target) = notify {
            cx.notify(target);
        }
    }
}

/// Row `.on_hover` listener for a sliding hover track.
///
/// Pass `owns_fill = true` when the row already paints its own active/selected
/// fill so the sliding pill steps aside invisibly while remaining anchored for
/// the next glide.
pub fn hover_track_row_listener(
    owner: EntityId,
    track_id: impl Into<SharedString>,
    row_key: impl Into<SharedString>,
    owns_fill: bool,
) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
    let track_id = track_id.into();
    let row_key = row_key.into();
    let owner = scoped_hover_owner().unwrap_or(owner);
    move |hovered, _window, cx| {
        let reduced = cx.reduce_motion();
        let now = Instant::now();
        let notify = HOVER_TRACKS.with(|tracks| {
            let mut tracks = tracks.borrow_mut();
            if *hovered {
                Some(tracks.enter_row_at(&track_id, &row_key, owns_fill, reduced, owner, now))
            } else {
                tracks.leave_row_at(&track_id, &row_key, reduced, owner, now)
            }
        });
        if let Some(target) = notify {
            cx.notify(target);
        }
    }
}

/// Row `.on_prepaint` callback that feeds the hovered row's exact window bounds
/// into `track_id` before the track's backdrop paints on the same frame.
pub fn hover_track_row_prepaint(
    track_id: impl Into<SharedString>,
    row_key: impl Into<SharedString>,
    radius_px: f32,
    owns_fill: bool,
) -> impl Fn(Bounds<Pixels>, &mut Window, &mut App) + 'static {
    let track_id = track_id.into();
    let row_key = row_key.into();
    move |bounds, _window, cx| {
        HOVER_TRACKS.with(|tracks| {
            tracks.borrow_mut().record_row_bounds_at(
                &track_id,
                &row_key,
                HoverTrackRect::from_bounds(bounds, radius_px),
                owns_fill,
                cx.reduce_motion(),
                Instant::now(),
            );
        });
    }
}

struct HoverTrackBackdropElement {
    track_id: SharedString,
    color: Hsla,
    suppressed: bool,
}

impl Element for HoverTrackBackdropElement {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (window.request_layout(Style::default(), [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut Window,
        cx: &mut App,
    ) {
        HOVER_TRACKS.with(|tracks| {
            tracks
                .borrow_mut()
                .begin_frame_at(&self.track_id, cx.reduce_motion(), Instant::now());
        });
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        _: &mut App,
    ) {
        let now = Instant::now();
        let sample = HOVER_TRACKS.with(|tracks| {
            tracks
                .borrow_mut()
                .sample_paint_at(&self.track_id, self.suppressed, now)
        });
        let Some(HoverTrackPaintSample {
            painted,
            next_owner,
        }) = sample
        else {
            return;
        };
        if let Some((rect, alpha)) = painted
            && rect.width > 0.0
            && rect.height > 0.0
        {
            let mut color = self.color;
            color.a *= alpha;
            window.paint_quad(fill(rect.to_bounds(), color).corner_radii(px(rect.radius)));
        }
        if let Some(owner) = next_owner {
            window.on_next_frame(move |_, cx| cx.notify(owner));
        }
    }
}

/// Registers a lightweight backdrop view as the sole notification target for
/// `track_id`, decoupling sliding hover animations from the row list view.
pub fn register_hover_track_backdrop_owner(track_id: &str, backdrop_owner: EntityId) {
    HOVER_TRACKS.with(|tracks| {
        tracks
            .borrow_mut()
            .register_backdrop_owner_at(track_id, backdrop_owner, Instant::now());
    });
}

struct HoverTrackRowsPrepaintMarkerElement {
    track_id: SharedString,
    owner: EntityId,
}

impl Element for HoverTrackRowsPrepaintMarkerElement {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (window.request_layout(Style::default(), [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut Window,
        cx: &mut App,
    ) {
        HOVER_TRACKS.with(|tracks| {
            tracks.borrow_mut().begin_rows_frame_at(
                &self.track_id,
                self.owner,
                cx.reduce_motion(),
                Instant::now(),
            );
        });
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
    }
}

/// Zero-size prepaint marker mounted at the start of a decoupled row list so
/// row bounds recorded during a list prepaint pass are tagged with a fresh
/// epoch without invalidating cached row bounds on backdrop-only frames.
pub fn hover_track_rows_prepaint_marker(
    owner: EntityId,
    track_id: impl Into<SharedString>,
) -> AnyElement {
    let owner = scoped_hover_owner().unwrap_or(owner);
    div()
        .absolute()
        .child(HoverTrackRowsPrepaintMarkerElement {
            track_id: track_id.into(),
            owner,
        })
        .into_any_element()
}

/// Glides `track_id` to `row_key` in response to keyboard focus or selection.
pub fn hover_track_focus_row(
    owner: EntityId,
    track_id: &str,
    row_key: &str,
    owns_fill: bool,
    cx: &mut App,
) {
    let owner = scoped_hover_owner().unwrap_or(owner);
    let reduced = cx.reduce_motion();
    let target = HOVER_TRACKS.with(|tracks| {
        tracks.borrow_mut().focus_row_at(
            track_id,
            row_key,
            owns_fill,
            reduced,
            owner,
            Instant::now(),
        )
    });
    cx.notify(target);
}

/// Releases keyboard focus on `row_key` for `track_id`.
pub fn hover_track_blur_row(owner: EntityId, track_id: &str, row_key: &str, cx: &mut App) {
    let owner = scoped_hover_owner().unwrap_or(owner);
    let reduced = cx.reduce_motion();
    let notify = HOVER_TRACKS.with(|tracks| {
        tracks
            .borrow_mut()
            .blur_row_at(track_id, row_key, reduced, owner, Instant::now())
    });
    if let Some(target) = notify {
        cx.notify(target);
    }
}

/// Sets or clears the resting row for `track_id` while nothing is pointed at.
pub fn hover_track_set_rest_row(
    owner: EntityId,
    track_id: &str,
    rest_row: Option<(&str, bool)>,
    cx: &mut App,
) {
    let owner = scoped_hover_owner().unwrap_or(owner);
    let reduced = cx.reduce_motion();
    let notify = HOVER_TRACKS.with(|tracks| {
        tracks
            .borrow_mut()
            .set_rest_row_at(track_id, rest_row, reduced, owner, Instant::now())
    });
    if let Some(target) = notify {
        cx.notify(target);
    }
}

/// Paints the shared sliding hover pill behind a container's rows.
///
/// Mount this as the first child of a `.relative()` (or scrollable) list
/// container; sibling rows record their bounds in `prepaint`, and this element
/// paints behind them in `paint` within the container's clip mask.
pub fn hover_track_backdrop(
    track_id: impl Into<SharedString>,
    color: Hsla,
    suppressed: bool,
) -> AnyElement {
    div()
        .absolute()
        .inset_0()
        .child(HoverTrackBackdropElement {
            track_id: track_id.into(),
            color,
            suppressed,
        })
        .into_any_element()
}

// ---------------------------------------------------------------------------
// Height morphs (the composer's density change)
// ---------------------------------------------------------------------------

/// One in-flight height morph: an eased glide from the height the surface had
/// when its target changed to the live target.
///
/// The morph animates the surface's COMMITTED height: the density decision
/// commits its final layout immediately (the input entity never remounts —
/// the caret survives) while the surface's height glides toward it. The
/// surface sits at the BOTTOM of the session column, so its bottom edge is
/// stationary on screen and only the top edge sweeps; the control row rides
/// the stationary bottom while the text glides with the top.
///
/// Like the hover fades, this is driven manually from wall time, never
/// `with_animation`: the composer's tree is rebuilt on every timeline frame,
/// and an element-id-keyed clock would replay the morph from 0 on any remount
/// mid-flight. The target is re-read every frame, so a draft that keeps
/// growing mid-morph moves the endpoint instead of finishing on a stale
/// height, and a reversal re-anchors at the CURRENT animated height.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HeightMorph {
    /// Rendered height when the target changed — the glide's start point.
    pub from: f32,
    pub started: Instant,
}

impl HeightMorph {
    fn duration() -> Duration {
        COMPOSER_MORPH.total().mul_f32(speed_scale())
    }

    /// Eased progress (0..1) at `now`.
    pub fn progress(&self, now: Instant) -> f32 {
        let duration = Self::duration();
        if duration.is_zero() {
            return 1.0;
        }
        let raw =
            now.saturating_duration_since(self.started).as_secs_f32() / duration.as_secs_f32();
        COMPOSER_MORPH.curve.eval(raw.clamp(0.0, 1.0))
    }

    pub fn settled(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.started) >= Self::duration()
    }

    /// The height to paint this frame: eased lerp from the change-time height
    /// to the LIVE target.
    pub fn height(&self, target: f32, now: Instant) -> f32 {
        lerp(self.from, target, self.progress(now))
    }
}

/// One surface's height-morph state: the last target it committed, the last
/// height it painted, and the morph in flight (if any).
#[derive(Debug, Clone, Copy)]
struct HeightEntry {
    target: f32,
    last_height: f32,
    morph: Option<HeightMorph>,
    /// Wall clock at the last read (liveness stamp — see [`HeightMorphs`]).
    seen: Instant,
    /// The view whose render reads this morph; it gets the follow-up frames.
    owner: EntityId,
}

/// Per-key height-morph store, the layout twin of [`HoverFades`].
///
/// Same threading and staleness rules: a main-thread `thread_local`, entries
/// stamped on read, pruned by [`HeightMorphs::tick_at`] when a full lease
/// passes unread so a remounted surface starts clean instead of inheriting a
/// dead entry's height.
#[derive(Default)]
pub struct HeightMorphs {
    entries: HashMap<String, HeightEntry>,
}

impl HeightMorphs {
    /// Resolve the height one surface paints this frame.
    ///
    /// `target` is the height the committed layout asks for. A changed target
    /// arms one morph from the last painted height (mid-flight that is the
    /// CURRENT animated height, so a reversal hands off seamlessly); an
    /// unchanged target never restarts the animation. `snap` (reduced motion,
    /// a session switch, or a first paint with no measured height) commits the
    /// target immediately and kills anything in flight.
    pub fn resolve_at(
        &mut self,
        key: &str,
        target: f32,
        snap: bool,
        owner: EntityId,
        now: Instant,
    ) -> f32 {
        let previous = self.entries.get(key).copied();
        let mut entry = match previous {
            Some(entry) => entry,
            None => HeightEntry {
                target,
                last_height: target,
                morph: None,
                seen: now,
                owner,
            },
        };
        entry.seen = now;
        entry.owner = owner;
        let changed = (entry.target - target).abs() > 0.5;
        let in_flight = entry.morph.is_some_and(|morph| !morph.settled(now));
        if snap || previous.is_none() {
            entry.morph = None;
        } else if changed && !in_flight {
            // A settled surface arms a fresh glide from its resting height.
            // A target that moves MID-flight is tracked by the running morph
            // — `height` lerps toward the live target — never restarted:
            // re-anchoring per keystroke would stretch the glide forever,
            // and a reversal at the far end of an ease-out has almost no
            // distance left to re-anchor over anyway.
            entry.morph = Some(HeightMorph {
                from: entry.last_height,
                started: now,
            });
        }
        entry.target = target;
        let height = match entry.morph {
            Some(morph) if !morph.settled(now) => morph.height(target, now),
            _ => {
                entry.morph = None;
                target
            }
        };
        entry.last_height = height;
        self.entries.insert(key.to_string(), entry);
        height
    }

    /// Once-per-frame bookkeeping (call exactly once per frame from the window
    /// root, beside [`HoverFades::tick_at`]): prune entries a full lease went
    /// unread, and hand every owner whose morph is still mid-flight to
    /// `schedule` so it can request its next frame.
    pub fn tick_at(&mut self, now: Instant, mut schedule: impl FnMut(EntityId)) {
        let mut active: Vec<EntityId> = Vec::new();
        self.entries.retain(|_, entry| {
            if now.saturating_duration_since(entry.seen) > HOVER_LEASE {
                return false;
            }
            let in_flight = entry.morph.is_some_and(|morph| !morph.settled(now));
            if in_flight && !active.contains(&entry.owner) {
                active.push(entry.owner);
            }
            true
        });
        for owner in active {
            schedule(owner);
        }
    }
}

thread_local! {
    static HEIGHT_MORPHS: RefCell<HeightMorphs> = RefCell::new(HeightMorphs::default());
}

thread_local! {
    /// The view a height morph should ask for its next frame while one is being
    /// built inside it.
    ///
    /// Same idea as the hover fades' owner scope, and it exists for the same
    /// reason times a hundred: the morph runs for a dozen frames, and the
    /// composer is hosted by a view of its own precisely so that a frame of its
    /// own does not rebuild the sidebar, every pane and the transcript beside
    /// it. Handing the morph the workbench's id made every one of those frames a
    /// whole-window rebuild, which is what a coarse, stepping glide looks like.
    static HEIGHT_OWNER_SCOPE: Cell<Option<EntityId>> = const { Cell::new(None) };
}

/// Runs `build` with `owner` as the height-morph owner for every
/// [`resolve_height`] built inside it.
///
/// The host view that embeds a morphing surface pushes its own id here, so the
/// frames the morph asks for repaint that view instead of whatever view happens
/// to be rendering the surface.
pub fn with_height_owner<R>(owner: EntityId, build: impl FnOnce() -> R) -> R {
    let previous = HEIGHT_OWNER_SCOPE.with(|scope| scope.replace(Some(owner)));
    let result = build();
    HEIGHT_OWNER_SCOPE.with(|scope| scope.set(previous));
    result
}

/// The host view that currently owns the height morph, if any.
fn scoped_height_owner() -> Option<EntityId> {
    HEIGHT_OWNER_SCOPE.with(Cell::get)
}

/// Resolve the height for `key` this frame (see [`HeightMorphs::resolve_at`]).
pub fn resolve_height(key: &str, target: f32, snap: bool, owner: EntityId) -> f32 {
    let owner = scoped_height_owner().unwrap_or(owner);
    HEIGHT_MORPHS.with(|morphs| {
        morphs
            .borrow_mut()
            .resolve_at(key, target, snap, owner, Instant::now())
    })
}

/// Whether `key`'s surface is mid-glide this frame.
///
/// A surface that is animating its own height is, by definition, about to be
/// repainted by the morph's own frame drive. A caller that measures it — the
/// composer parks its bounds for the menus it anchors — can ask here before
/// asking for a repaint of its own, so one glide does not wake every view that
/// watches the measurement.
pub fn height_morph_in_flight(key: &str) -> bool {
    HEIGHT_MORPHS.with(|morphs| {
        let morphs = morphs.borrow();
        let now = Instant::now();
        morphs
            .entries
            .get(key)
            .is_some_and(|entry| entry.morph.is_some_and(|morph| !morph.settled(now)))
    })
}

/// Frame-drive hook for height morphs: call ONCE per frame beside
/// [`schedule_hover_frames`].
pub fn schedule_height_morph_frames(window: &mut Window) {
    HEIGHT_MORPHS.with(|morphs| {
        morphs.borrow_mut().tick_at(Instant::now(), |owner| {
            window.on_next_frame(move |_, cx| cx.notify(owner));
        });
    });
}

/// Linear interpolation (layout tweens, color channels).
pub fn lerp(from: f32, to: f32, t: f32) -> f32 {
    from + (to - from) * t
}

/// Blend two colors by `t` the way the browser transitions them: component
/// interpolation in sRGB with premultiplied alpha — a wash fading in from
/// transparent brightens without passing through grey.
pub fn mix(from: Hsla, to: Hsla, t: f32) -> Hsla {
    let t = t.clamp(0.0, 1.0);
    if t <= 0.0 {
        return from;
    }
    if t >= 1.0 {
        return to;
    }
    let (f, g) = (Rgba::from(from), Rgba::from(to));
    let a = lerp(f.a, g.a, t);
    if a <= f32::EPSILON {
        // Both endpoints (effectively) transparent — carry the target's hue.
        return Hsla::from(Rgba { a: 0.0, ..g });
    }
    Hsla::from(Rgba {
        r: lerp(f.r * f.a, g.r * g.a, t) / a,
        g: lerp(f.g * f.a, g.g * g.a, t) / a,
        b: lerp(f.b * f.a, g.b * g.a, t) / a,
        a,
    })
}

/// The standard hover blend: rest → hover color at `key`'s current progress.
pub fn hover_blend(key: &str, rest: Hsla, hover: Hsla) -> Hsla {
    mix(rest, hover, hover_t(key))
}

// ---------------------------------------------------------------------------
// Reduced motion + measurement knob
// ---------------------------------------------------------------------------

/// Dev/measurement knob (`VIBEX_MOTION_SCALE`, default 1): stretches every
/// catalog timeline by this factor — e.g. `VIBEX_MOTION_SCALE=10` slows the
/// 150ms hover fades to 1.5s so the blend can be inspected frame by frame.
/// Read once; never set in production.
pub fn speed_scale() -> f32 {
    static SCALE: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *SCALE.get_or_init(|| {
        std::env::var("VIBEX_MOTION_SCALE")
            .ok()
            .and_then(|v| v.parse::<f32>().ok())
            .filter(|s| s.is_finite())
            .map(|s| s.clamp(0.01, 100.0))
            .unwrap_or(1.0)
    })
}

/// Global reduced-motion flag. gpui snaps every `with_animation` element when
/// set (end state for oneshots, rest state for loops) and schedules no frames.
pub fn reduced_motion(cx: &App) -> bool {
    cx.reduce_motion()
}

/// The user's reduced-motion preference, kept apart from the effective
/// `App::reduce_motion` flag so the workbench can pause animations for a
/// second reason — the window not being active — without forgetting the
/// setting.
static USER_REDUCED_MOTION: AtomicBool = AtomicBool::new(false);

/// Whether the workbench window is currently inactive (unfocused, minimized,
/// or hidden). A window nobody is looking at gains nothing from an animation
/// running, and a repeating one keeps the compositor busy for as long as it is
/// mounted.
static WINDOW_INACTIVE: AtomicBool = AtomicBool::new(false);

/// Whether an inactive window should also stop animating.
///
/// Off by default: the pause saves power, but it freezes a backgrounded
/// workbench mid-animation, so it is opt-in through the appearance settings.
static PAUSE_INACTIVE_ANIMATION: AtomicBool = AtomicBool::new(false);

/// Record the user's reduced-motion preference and re-derive the effective
/// flag. Called whenever the appearance settings are applied.
pub fn set_user_reduced_motion(reduced: bool, cx: &mut App) {
    USER_REDUCED_MOTION.store(reduced, Ordering::Relaxed);
    sync_reduce_motion(cx);
}

/// Record whether an inactive window should pause its animations, and
/// re-derive the effective flag. Called whenever the appearance settings are
/// applied.
pub fn set_pause_inactive_animation(enabled: bool, cx: &mut App) {
    PAUSE_INACTIVE_ANIMATION.store(enabled, Ordering::Relaxed);
    sync_reduce_motion(cx);
}

/// Whether a window that is not active should stand rendering still right now.
///
/// [`sync_reduce_motion`] already folds the preference into gpui's global
/// `App::reduce_motion` flag, which covers every `with_animation` element.
/// Callers that drive their own frames — the status spinners, the terminal
/// cursor blink, the turn timer — are not covered by it and ask through here
/// instead, with their own reading of the window state. Skipping that work
/// whenever the window is inactive freezes a backgrounded window the user
/// asked to keep animating, which is why the preference has to be part of the
/// decision.
pub fn pauses_while_inactive(window_inactive: bool) -> bool {
    inactive_window_pause(
        PAUSE_INACTIVE_ANIMATION.load(Ordering::Relaxed),
        window_inactive,
    )
}

/// The decision [`pauses_while_inactive`] makes, as a pure function so the
/// truth table is testable without an `App`.
fn inactive_window_pause(pause_inactive_animation: bool, window_inactive: bool) -> bool {
    pause_inactive_animation && window_inactive
}

/// Record whether the workbench window is active. While it is not — and the
/// setting asks for it — every `with_animation` element snaps to its rest state
/// and schedules no frames; gpui already implements that behind
/// `App::reduce_motion`, so the gate reuses it rather than tracking each
/// animation individually.
pub fn set_window_active(active: bool, cx: &mut App) {
    WINDOW_INACTIVE.store(!active, Ordering::Relaxed);
    sync_reduce_motion(cx);
}

fn sync_reduce_motion(cx: &mut App) {
    let reduced = effective_reduced_motion(
        USER_REDUCED_MOTION.load(Ordering::Relaxed),
        PAUSE_INACTIVE_ANIMATION.load(Ordering::Relaxed),
        WINDOW_INACTIVE.load(Ordering::Relaxed),
    );
    cx.set_reduce_motion(reduced);
}

/// Whether the workbench window is currently inactive (unfocused, minimized,
/// or hidden). Background timers use this to skip repaints nobody can see.
pub fn window_is_inactive() -> bool {
    WINDOW_INACTIVE.load(Ordering::Relaxed)
}

/// The three inputs to [`sync_reduce_motion`], as a pure function so the truth
/// table — in particular that an inactive window only pauses when the setting
/// asks for it — is testable without an `App`.
fn effective_reduced_motion(
    user_reduced_motion: bool,
    pause_inactive_animation: bool,
    window_inactive: bool,
) -> bool {
    user_reduced_motion || inactive_window_pause(pause_inactive_animation, window_inactive)
}

// ---------------------------------------------------------------------------
// Animated hosts
// ---------------------------------------------------------------------------

/// The element an animation wraps, rebuilt with the phase it is drawn at.
type AnimatedBuild = Rc<dyn Fn(f32) -> AnyElement>;

/// One decorative animation, mounted in a view of its own.
///
/// `with_animation` asks the view it was built in for its next frame — its
/// scheduled re-render notifies [`Window::current_view`](gpui::Window) — and a
/// view that was notified rebuilds itself, however deep inside it the animation
/// sat. Built inline in the workbench's render, every animating mark (a live
/// label's sweep, a running row's activity dot, the composer companion's lane)
/// therefore asked for a workbench frame thirty times a second, and each of
/// those frames rebuilt the whole page: `prepaint` alone measured 8ms on a quiet
/// session and 50ms on a long one. A mark that costs its page that much does not
/// move at 30fps; it moves in whatever gaps the page could afford, which is
/// what "the animation stutters at high fps" looks like from the outside.
///
/// gpui draws a nested view again from last frame instead of rebuilding the view
/// around it: notifying a child splices rather than walks. So the mark is
/// mounted here, and the frames its animation asks for land on a subtree the
/// size of the mark.
///
/// The wrapper the caller drew — `style` and `debug_selector` — moves onto the
/// host's own root, so the swap moves nothing on screen.
/// Builds a repeating animation whose phase AND wake schedule are locked to
/// GPUI's shared `synced_animation_epoch` at `max_fps`.
///
/// `gpui::Animation::with_max_fps` schedules each widget's next wake at
/// `now + 1/max_fps` relative to that widget's own render time, so independent
/// 30fps animations (sidebar shimmer + activity indicator + timeline shimmer +
/// spinner + companion) beat out of phase and drive the window to 45–55fps.
/// Setting `steps = round(duration * max_fps)` alongside `repeat_synced()` makes
/// `gpui::AnimationElement` compute every wake deadline from the shared
/// `synced_animation_epoch`, coalescing all repeating animations onto one shared
/// phase grid while keeping `.max_fps` populated for budget checks.
pub(crate) fn synced_repeating_animation(duration: Duration, max_fps: f32) -> Animation {
    let mut animation = Animation::new(duration)
        .repeat_synced()
        .with_max_fps(max_fps);
    if !duration.is_zero() && max_fps.is_finite() && max_fps > 0.0 {
        let steps = (duration.as_secs_f64() * f64::from(max_fps)).round();
        if steps >= 1.0 && steps <= usize::MAX as f64 {
            animation = animation.with_steps(steps as usize);
        }
    }
    animation
}

pub(crate) struct AnimatedHost {
    style: StyleRefinement,
    debug_selector: Option<SharedString>,
    id: ElementId,
    animation: Animation,
    build: AnimatedBuild,
}

impl AnimatedHost {
    pub(crate) fn new(
        style: StyleRefinement,
        debug_selector: Option<SharedString>,
        id: ElementId,
        animation: Animation,
        build: impl Fn(f32) -> AnyElement + 'static,
    ) -> Self {
        Self {
            style,
            debug_selector,
            id,
            animation,
            build: Rc::new(build),
        }
    }
}

impl Default for AnimatedHost {
    fn default() -> Self {
        Self {
            style: StyleRefinement::default(),
            debug_selector: None,
            id: ElementId::Name("animated-host".into()),
            animation: Animation::new(Duration::from_millis(1))
                .repeat()
                .with_max_fps(1.0),
            build: Rc::new(|_| Empty.into_any_element()),
        }
    }
}

impl Render for AnimatedHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let mut slot = div().refine_style(&self.style);
        if let Some(selector) = self.debug_selector.clone() {
            slot = slot.debug_selector(move || selector.to_string());
        }
        let build = self.build.clone();
        slot.with_animation(
            self.id.clone(),
            self.animation.clone(),
            move |this, phase| this.child(build(phase)),
        )
    }
}

/// Mounts `host` as a `.cached(cache_style)` view under `key`.
///
/// The key is what keeps one entity across the parent's rebuilds — the same
/// mark keeps the same host, and its phase with it. Along with the element, the
/// host goes away, so a row that scrolls out of view leaves nothing behind.
///
/// Inside a `.cached()` parent view (`SidebarView`, `TimelineSurfaceView`,
/// `ChildAgentRailView`), gpui-fast's `splice_cached` requires every dirty
/// nested view to also be `.cached()` — otherwise a single 30fps tick from an
/// uncached child forces the entire cached parent to rebuild in `prepaint`.
///
/// Callers must pass a `cache_style` whose outer box is fully determined by
/// style (e.g. a fixed square for an indicator, or `absolute().inset_0()` over
/// a static layout sizer for text) because `.cached()` lays out its slot
/// without measuring children.
///
/// This deliberately does not go through `Window::use_keyed_state`: that
/// observes the state it hands out and notifies the view that created it
/// whenever it changes, so every frame the host drew would notify the page and
/// put the work this host exists to absorb straight back on it. Kept as element
/// state instead, the host has one listener — its own animation — and the page
/// hears nothing.
struct SharedAnimatedHost {
    inner: Rc<RefCell<AnimatedHost>>,
}

impl Render for SharedAnimatedHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let host = self.inner.borrow();
        let mut slot = div().refine_style(&host.style);
        if let Some(selector) = host.debug_selector.clone() {
            slot = slot.debug_selector(move || selector.to_string());
        }
        let build = host.build.clone();
        slot.with_animation(
            host.id.clone(),
            host.animation.clone(),
            move |this, phase| this.child(build(phase)),
        )
    }
}

pub(crate) fn animated_host_cached(
    window: &mut Window,
    cx: &mut App,
    key: impl Into<ElementId>,
    cache_style: StyleRefinement,
    host: AnimatedHost,
) -> AnyElement {
    type SharedHost = Rc<RefCell<AnimatedHost>>;
    // Store the mutable payload alongside the entity handle in element state
    // so parent rebuilds refresh the payload without calling `entity.update`,
    // `entity.read`, or `cx.notify` during draw: otherwise `entity` enters the
    // parent's `own_dependencies` and breaks `gpui-fast`'s `splice_cached`
    // after the first parent rebuild.
    let pending = RefCell::new(Some(host));
    let entity = window.with_global_id(key.into(), |global_id, window| {
        window.with_element_state::<(Entity<SharedAnimatedHost>, SharedHost), _>(
            global_id,
            |state, _| match state {
                Some((entity, shared)) => {
                    if let Some(host) = pending.borrow_mut().take() {
                        *shared.borrow_mut() = host;
                    }
                    (entity.clone(), (entity, shared))
                }
                None => {
                    let host = pending.borrow_mut().take().unwrap_or_default();
                    let shared = Rc::new(RefCell::new(host));
                    let inner = shared.clone();
                    let entity = cx.new(|_| SharedAnimatedHost { inner });
                    (entity.clone(), (entity, shared))
                }
            },
        )
    });
    entity.cached(cache_style).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    /// A mark's frames repaint the mark, not the page that holds it.
    ///
    /// This is the whole point of [`AnimatedHost`]: `with_animation` asks the
    /// view it was built in for its next frame, so a mark built inline in the
    /// workbench's render asked the workbench for thirty frames a second and got
    /// a whole-page rebuild for each one — the cost that turns a steady swim
    /// into a stall and a jump. Counting renders is the assertion: the page
    /// keeps the one render it had, the host takes the mark's frame.
    #[gpui::test]
    fn an_animated_host_draws_its_frames_without_rebuilding_the_page(cx: &mut TestAppContext) {
        struct Page {
            renders: Rc<Cell<usize>>,
            host: Entity<AnimatedHost>,
        }
        impl Render for Page {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                self.renders.set(self.renders.get() + 1);
                div().size_full().child(self.host.clone())
            }
        }

        let page_renders = Rc::new(Cell::new(0));
        let mark_renders = Rc::new(Cell::new(0));
        let marked = mark_renders.clone();
        let host = cx.new(|_| {
            AnimatedHost::new(
                StyleRefinement::default().w(px(16.0)).h(px(16.0)),
                None,
                ElementId::Name("animated-mark".into()),
                Animation::new(Duration::from_secs(1))
                    .repeat()
                    .with_max_fps(30.0),
                move |_| {
                    marked.set(marked.get() + 1);
                    Empty.into_any_element()
                },
            )
        });
        let (_, cx) = cx.add_window_view({
            let page_renders = page_renders.clone();
            let host = host.clone();
            move |_, _| Page {
                renders: page_renders,
                host,
            }
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        let (page_before, mark_before) = (page_renders.get(), mark_renders.get());
        assert!(mark_before > 0, "the mark draws at least once");

        // The frame a mark's animation asks for, thirty times a second.
        cx.update(|_, cx| host.update(cx, |_, cx| cx.notify()));
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });

        assert_eq!(
            page_renders.get(),
            page_before,
            "the page is drawn again from last frame, not rebuilt"
        );
        assert!(
            mark_renders.get() > mark_before,
            "the mark's own frame is drawn"
        );
    }

    /// A `.cached()` animated host inside a `.cached()` parent splices in place
    /// instead of busting the cached parent's prepaint cache on every tick.
    #[gpui::test]
    fn a_cached_animated_host_splices_inside_a_cached_parent(cx: &mut TestAppContext) {
        struct CachedPanel {
            renders: Rc<Cell<usize>>,
            host: Entity<AnimatedHost>,
        }
        impl Render for CachedPanel {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                self.renders.set(self.renders.get() + 1);
                div().size_full().child(
                    self.host
                        .clone()
                        .cached(StyleRefinement::default().w(px(16.0)).h(px(16.0))),
                )
            }
        }

        struct Shell {
            panel: Entity<CachedPanel>,
        }
        impl Render for Shell {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().size_full().child(
                    self.panel
                        .clone()
                        .cached(StyleRefinement::default().size_full()),
                )
            }
        }

        let panel_renders = Rc::new(Cell::new(0));
        let mark_renders = Rc::new(Cell::new(0));
        let marked = mark_renders.clone();
        let host = cx.new(|_| {
            AnimatedHost::new(
                StyleRefinement::default().size_full(),
                None,
                ElementId::Name("cached-animated-mark".into()),
                Animation::new(Duration::from_secs(1))
                    .repeat()
                    .with_max_fps(30.0),
                move |_| {
                    marked.set(marked.get() + 1);
                    Empty.into_any_element()
                },
            )
        });
        let panel = cx.new({
            let panel_renders = panel_renders.clone();
            let host = host.clone();
            move |_| CachedPanel {
                renders: panel_renders,
                host,
            }
        });
        let (_, cx) = cx.add_window_view(move |_, _| Shell { panel });
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        let (panel_before, mark_before) = (panel_renders.get(), mark_renders.get());
        assert!(mark_before > 0, "the cached mark draws at least once");

        cx.update(|_, cx| host.update(cx, |_, cx| cx.notify()));
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });

        assert_eq!(
            panel_renders.get(),
            panel_before,
            "ticking a cached AnimatedHost must splice inside a cached parent without rebuilding it"
        );
        assert!(
            mark_renders.get() > mark_before,
            "the cached mark's own frame is drawn"
        );
    }

    /// Even after a `.cached()` parent legitimately rebuilds and updates the
    /// payload passed to [`animated_host_cached`], subsequent ticks of the
    /// animated host must still splice in place without rebuilding the parent.
    #[gpui::test]
    fn animated_host_cached_keeps_splicing_after_parent_rebuilds(cx: &mut TestAppContext) {
        struct CachedParent {
            renders: Rc<Cell<usize>>,
            marks: Rc<Cell<usize>>,
            version: usize,
        }

        impl Render for CachedParent {
            fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                self.renders.set(self.renders.get() + 1);
                let marks = self.marks.clone();
                let _version = self.version;
                div().size_full().child(animated_host_cached(
                    window,
                    cx,
                    "rebuilt-parent-host",
                    StyleRefinement::default().w(px(16.0)).h(px(16.0)),
                    AnimatedHost::new(
                        StyleRefinement::default().size_full(),
                        None,
                        ElementId::Name("rebuilt-parent-host-anim".into()),
                        Animation::new(Duration::from_secs(1))
                            .repeat()
                            .with_max_fps(30.0),
                        move |_| {
                            marks.set(marks.get() + 1);
                            Empty.into_any_element()
                        },
                    ),
                ))
            }
        }

        struct Shell {
            parent: Entity<CachedParent>,
        }

        impl Render for Shell {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().size_full().child(
                    self.parent
                        .clone()
                        .cached(StyleRefinement::default().size_full()),
                )
            }
        }

        let parent_renders = Rc::new(Cell::new(0));
        let mark_renders = Rc::new(Cell::new(0));
        let parent = cx.new({
            let parent_renders = parent_renders.clone();
            let mark_renders = mark_renders.clone();
            move |_| CachedParent {
                renders: parent_renders,
                marks: mark_renders,
                version: 0,
            }
        });
        let (_, cx) = cx.add_window_view({
            let parent = parent.clone();
            move |_, _| Shell { parent }
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        assert_eq!(parent_renders.get(), 1);

        // Legitimate parent rebuild (e.g. a streamed token arriving in the
        // transcript): refreshes the host's payload via element state.
        cx.update(|_, cx| {
            parent.update(cx, |this, cx| {
                this.version += 1;
                cx.notify();
            });
        });
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        assert_eq!(parent_renders.get(), 2);

        // Subsequent animation ticks must splice without rebuilding the parent.
        let marks_before_ticks = mark_renders.get();
        for _ in 0..3 {
            cx.background_executor
                .advance_clock(Duration::from_millis(50));
            cx.run_until_parked();
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
        }
        assert_eq!(
            parent_renders.get(),
            2,
            "animated_host_cached must not pollute parent own_dependencies after a rebuild"
        );
        assert!(
            mark_renders.get() > marks_before_ticks,
            "the cached animated host must keep advancing its own frames"
        );
    }

    #[test]
    fn synced_repeating_animation_aligns_all_30hz_and_10hz_cycles_to_one_grid() {
        for (duration_ms, fps, expected_steps) in [
            (800u64, 30.0f32, 24usize),
            (1_200, 30.0, 36),
            (2_000, 30.0, 60),
            (2_100, 30.0, 63),
            (60_000, 30.0, 1_800),
            (800, 10.0, 8),
        ] {
            let animation = synced_repeating_animation(Duration::from_millis(duration_ms), fps);
            assert!(
                animation.synced,
                "must be phase-locked to synced_animation_epoch"
            );
            assert!(!animation.oneshot, "must repeat");
            assert_eq!(animation.max_fps, Some(fps));
            assert_eq!(
                animation.steps.map(std::num::NonZeroUsize::get),
                Some(expected_steps),
                "duration {duration_ms}ms @ {fps}fps should align to {expected_steps} steps"
            );
        }
    }

    /// Stand-in owner for the fade store; the tests only care that a fade
    /// remembers which view to drive.
    /// The stand-in owner is built at runtime: `EntityId` has no const
    /// constructor in this gpui version, and the tests only compare ids.
    fn owner() -> EntityId {
        EntityId::from(7)
    }

    /// Collect the owners a tick wants to keep drawing.
    fn tick_owners(fades: &mut HoverFades, now: Instant) -> Vec<EntityId> {
        let mut owners = Vec::new();
        fades.tick_at(now, |owner| owners.push(owner));
        owners
    }

    fn assert_close(actual: f32, expected: f32, tol: f32, ctx: &str) {
        assert!(
            (actual - expected).abs() <= tol,
            "{ctx}: got {actual}, expected {expected} ±{tol}"
        );
    }

    #[test]
    fn eval_never_escapes_unit_interval_dense_sweep() {
        // f32 rounding produced 1.000000119 near the tail of EASE_OUT_EXPO,
        // tripping gpui's `delta ∈ [0,1]` assert. Sweep densely,
        // including the values right below 1.0 where Newton lands closest to
        // the endpoint.
        for curve in [EASE_OUT_EXPO, EASE_OUT, EASE, EASE_IN_OUT, EASE_TAILWIND] {
            for i in 0..=100_000u32 {
                let x = i as f32 / 100_000.0;
                let y = curve.eval(x);
                assert!((0.0..=1.0).contains(&y), "eval({x}) = {y} escaped [0,1]");
            }
            for x in [0.999_999f32, 0.999_999_9, 1.0 - f32::EPSILON] {
                let y = curve.eval(x);
                assert!((0.0..=1.0).contains(&y), "eval({x}) = {y} escaped [0,1]");
            }
        }
    }

    #[test]
    fn exit_is_quicker_than_entry() {
        // Exits get out of the way: a close must never outlast its open.
        let pair = [(MENU_IN.duration_ms, MENU_OUT.duration_ms)];
        for (open, close) in pair {
            assert!(close < open, "close {close}ms must beat open {open}ms");
        }
        assert_eq!(MENU_OUT.delay_ms, MENU_IN.delay_ms);
    }

    #[test]
    fn exit_progress_is_monotonic_and_bounded() {
        let since = Instant::now();
        let first = exit_progress(since);
        assert!((0.0..=1.0).contains(&first), "progress escaped [0,1]");
        // Wall-clock derived, so a fresh instant reads near the start and an
        // elapsed timeline reads exactly 1 — never a replay from 0.
        assert!(first < 0.5);
        assert_eq!(exit_progress(since - MENU_OUT.total() * 2), 1.0);
    }

    #[test]
    fn bezier_linear_is_identity() {
        let linear = CubicBezier::new(0.0, 0.0, 1.0, 1.0);
        for x in [0.0, 0.1, 0.25, 0.5, 0.75, 0.9, 1.0] {
            assert_close(linear.eval(x), x, 1e-4, "linear");
        }
    }

    #[test]
    fn bezier_known_values() {
        // References computed independently with 80-step bisection.
        let cases: [(&str, CubicBezier, [f32; 5]); 3] = [
            (
                "expo",
                EASE_OUT_EXPO,
                [0.494391, 0.825622, 0.971779, 0.997677, 0.999878],
            ),
            (
                "ease-out",
                EASE_OUT,
                [0.160572, 0.378138, 0.684643, 0.906535, 0.982973],
            ),
            (
                "ease",
                EASE,
                [0.094796, 0.408511, 0.802403, 0.960459, 0.994316],
            ),
        ];
        for (name, curve, expected) in cases {
            for (x, want) in [0.1, 0.25, 0.5, 0.75, 0.9].into_iter().zip(expected) {
                assert_close(curve.eval(x), want, 1e-3, name);
            }
        }
    }

    #[test]
    fn bezier_endpoints_and_clamping() {
        for curve in [EASE_OUT_EXPO, EASE_OUT, EASE, EASE_IN_OUT, EASE_TAILWIND] {
            assert_eq!(curve.eval(0.0), 0.0);
            assert_eq!(curve.eval(1.0), 1.0);
            assert_eq!(curve.eval(-0.5), 0.0);
            assert_eq!(curve.eval(1.5), 1.0);
        }
    }

    #[test]
    fn bezier_is_monotonic_for_catalog_curves() {
        for curve in [EASE_OUT_EXPO, EASE_OUT, EASE, EASE_IN_OUT, EASE_TAILWIND] {
            let mut last = 0.0;
            for i in 0..=100 {
                let y = curve.eval(i as f32 / 100.0);
                assert!(y >= last - 1e-4, "monotonicity violated at {i}");
                last = y;
            }
        }
    }

    #[test]
    fn catalog_timings() {
        assert_eq!(FADE_IN.duration_ms, 500);
        assert_eq!(FADE_QUICK.duration_ms, 150);
        assert_eq!(OVERLAY_FADE.duration_ms, 200);
        assert_eq!(MENU_IN.duration_ms, 140);
        assert_eq!(DIALOG_IN.duration_ms, 180);
        assert_eq!(RESIZE.duration_ms, 200);
        assert_eq!(HOVER_FADE.duration_ms, 150);
        assert_eq!(EASE_OUT_EXPO, CubicBezier::new(0.16, 1.0, 0.3, 1.0));
        assert_eq!(EASE_TAILWIND, CubicBezier::new(0.4, 0.0, 0.2, 1.0));
    }

    #[test]
    fn spec_delay_holds_then_runs() {
        let delayed = MotionSpec::new(500, EASE).with_delay(150);
        assert_eq!(delayed.total(), Duration::from_millis(650));
        assert_eq!(delayed.progress(0.0), 0.0);
        // Still inside the delay window at raw 0.2 (130ms < 150ms).
        assert_eq!(delayed.progress(0.2), 0.0);
        // Fully done at the end; clamped beyond.
        assert_eq!(delayed.progress(1.0), 1.0);
        assert_eq!(delayed.progress(2.0), 1.0);
        // No-delay specs pass straight through the curve.
        assert_close(
            FADE_IN.progress(0.5),
            EASE_OUT_EXPO.eval(0.5),
            1e-6,
            "no-delay",
        );
    }

    #[test]
    fn hover_fade_ramps_and_reverses_continuously() {
        let mut fades = HoverFades::default();
        let t0 = Instant::now();
        let ms = |m: u64| t0 + Duration::from_millis(m);

        // Enter: 0 at the flip, mid-flight strictly between, 1 at 150ms.
        fades.set_at("pill", true, false, owner(), t0);
        assert_eq!(fades.value_at("pill", t0), 0.0);
        let mid = fades.value_at("pill", ms(75));
        assert!(mid > 0.0 && mid < 1.0, "mid-flight enter: {mid}");
        assert_eq!(fades.value_at("pill", ms(150)), 1.0);
        assert_eq!(fades.value_at("pill", ms(400)), 1.0, "clamps past the end");

        // Leave mid-flight re-anchors at the current value — no jump.
        fades.set_at("pill", true, false, owner(), t0);
        let at_flip = fades.value_at("pill", ms(75));
        fades.set_at("pill", false, false, owner(), ms(75));
        let after_flip = fades.value_at("pill", ms(75));
        assert!(
            (after_flip - at_flip).abs() < 1e-4,
            "continuity: {at_flip} vs {after_flip}"
        );
        let falling = fades.value_at("pill", ms(140));
        assert!(falling < after_flip, "fades back down");
        assert_eq!(fades.value_at("pill", ms(225)), 0.0, "lands at rest");
    }

    #[test]
    fn hover_fade_reduced_motion_snaps() {
        let mut fades = HoverFades::default();
        let t0 = Instant::now();
        fades.set_at("row", true, true, owner(), t0);
        assert_eq!(fades.value_at("row", t0), 1.0, "enter snaps to 1");
        assert_eq!(fades.icon_value_at("row", t0), 0.0, "icon stays at rest");
        let mut scheduled = Vec::new();
        fades.tick_at(t0, |id| scheduled.push(id));
        assert!(
            scheduled.is_empty(),
            "reduced motion schedules no follow-up frames"
        );
        fades.set_at("row", false, true, owner(), t0);
        assert_eq!(fades.value_at("row", t0), 0.0, "leave snaps to 0");
    }

    #[test]
    fn icon_hover_extends_frame_window_and_reverses_continuously() {
        let mut fades = HoverFades::default();
        let t0 = Instant::now();
        let ms = |m: u64| t0 + Duration::from_millis(m);

        fades.set_at("gear", true, false, owner(), t0);
        assert_eq!(fades.icon_value_at("gear", t0), 0.0);

        // At 180ms the 150ms color fade is settled, while the 300ms icon morph
        // is still in flight and must keep scheduling frames.
        let mid = fades.icon_value_at("gear", ms(180));
        assert!(mid > 0.55 && mid < 0.65, "linear 180/300 progress: {mid}");
        let mut scheduled = Vec::new();
        fades.tick_at(ms(180), |id| scheduled.push(id));
        assert_eq!(scheduled, vec![owner()]);

        // Leaving mid-flight re-anchors smoothly from the sampled icon progress.
        fades.set_at("gear", false, false, owner(), ms(180));
        let at_flip = fades.icon_value_at("gear", ms(180));
        assert!(
            (at_flip - mid).abs() < 1e-4,
            "continuous reversal: {mid} vs {at_flip}"
        );
        let settled = fades.icon_value_at("gear", ms(490));
        assert_eq!(settled, 0.0);

        // Re-entering inside the cooldown window suppresses twitching while
        // still letting the button's color wash respond immediately.
        fades.set_at("gear", true, false, owner(), ms(520));
        assert_eq!(fades.icon_value_at("gear", ms(600)), 0.0);
        assert!(fades.value_at("gear", ms(600)) > 0.0);

        // Once cooldown expires, leaving and hovering again triggers smoothly.
        fades.set_at("gear", false, false, owner(), ms(700));
        fades.set_at("gear", true, false, owner(), ms(720));
        assert!(fades.icon_value_at("gear", ms(870)) > 0.4);
    }

    /// An inactive window only stops animating when the setting asks for it.
    ///
    /// The default must leave a backgrounded workbench animating: the pause is
    /// a power optimization, and it froze the window in a way the user could
    /// see, so it is now opt-in.
    #[test]
    fn inactive_window_pauses_only_when_the_setting_is_on() {
        assert!(
            !effective_reduced_motion(false, false, true),
            "an inactive window keeps animating by default"
        );
        assert!(!effective_reduced_motion(false, false, false));
        assert!(
            effective_reduced_motion(false, true, true),
            "the setting pauses an inactive window"
        );
        assert!(
            !effective_reduced_motion(false, true, false),
            "the setting says nothing about an active window"
        );
        assert!(
            effective_reduced_motion(true, false, false),
            "the user's own preference still snaps animations"
        );
        assert!(effective_reduced_motion(true, true, true));
    }

    /// Frame drivers the motion gate cannot reach — the status spinners, the
    /// terminal cursor blink, the turn timer — go through
    /// [`pauses_while_inactive`], and it has to answer the same way: an
    /// inactive window only holds those frames when the setting asks for it.
    ///
    /// The regression this pins is a driver that skipped its work because the
    /// window was inactive while the preference was off, which froze a
    /// backgrounded workbench the user had asked to keep animating.
    #[test]
    fn self_driven_frames_pause_only_when_the_setting_asks() {
        assert!(
            !inactive_window_pause(false, true),
            "the preference off never pauses, however inactive the window is"
        );
        assert!(!inactive_window_pause(false, false));
        assert!(
            inactive_window_pause(true, true),
            "the preference pauses an inactive window"
        );
        assert!(
            !inactive_window_pause(true, false),
            "the preference says nothing about an active window"
        );
    }

    #[test]
    fn hover_fade_leave_without_enter_is_inert() {
        let mut fades = HoverFades::default();
        let t0 = Instant::now();
        fades.set_at("ghost", false, false, owner(), t0);
        assert!(fades.entries.is_empty(), "no entry for a leave-only key");
        assert_eq!(fades.value_at("ghost", t0), 0.0);
    }

    #[test]
    fn height_morph_glides_to_the_live_target_and_reverses_continuously() {
        let mut morphs = HeightMorphs::default();
        let t0 = Instant::now();
        let ms = |m: u64| t0 + Duration::from_millis(m);

        // First paint commits the target without a morph.
        assert_eq!(
            morphs.resolve_at("composer", 64.0, false, owner(), t0),
            64.0
        );
        // A changed target starts the glide at the last painted height.
        assert_eq!(
            morphs.resolve_at("composer", 136.0, false, owner(), t0),
            64.0
        );
        let mid = morphs.resolve_at("composer", 136.0, false, owner(), ms(90));
        assert!(mid > 64.0 && mid < 136.0, "mid-flight: {mid}");
        assert_eq!(
            morphs.resolve_at("composer", 136.0, false, owner(), ms(180)),
            136.0
        );

        // A reversal mid-flight re-anchors at the CURRENT animated height:
        // the frame after the flip continues from where the glide was —
        // never a pop back to an endpoint. Ease-out covers most of the
        // distance in the first frames, so the reads sit right at the start.
        morphs.resolve_at("composer", 64.0, false, owner(), ms(200));
        let growing = morphs.resolve_at("composer", 136.0, false, owner(), ms(201));
        assert!(growing > 64.0 && growing <= 136.0, "mid-flight: {growing}");
        let at_flip = morphs.resolve_at("composer", 64.0, false, owner(), ms(202));
        assert!(
            at_flip <= growing && growing - at_flip < 16.0,
            "continuity: {growing} vs {at_flip}"
        );
        let falling = morphs.resolve_at("composer", 64.0, false, owner(), ms(280));
        assert!(falling < at_flip, "glides back down");
        assert_eq!(
            morphs.resolve_at("composer", 64.0, false, owner(), ms(390)),
            64.0
        );
    }

    #[test]
    fn height_morph_tracks_a_target_that_moves_mid_flight() {
        let mut morphs = HeightMorphs::default();
        let t0 = Instant::now();
        let ms = |m: u64| t0 + Duration::from_millis(m);
        morphs.resolve_at("composer", 64.0, false, owner(), t0);
        morphs.resolve_at("composer", 136.0, false, owner(), t0);
        // The draft keeps growing: the morph aims at the new endpoint instead
        // of finishing on the stale one.
        let mid = morphs.resolve_at("composer", 180.0, false, owner(), ms(90));
        assert!(mid > 64.0 && mid < 180.0, "mid-flight: {mid}");
        assert_eq!(
            morphs.resolve_at("composer", 180.0, false, owner(), ms(180)),
            180.0
        );
    }

    #[test]
    fn height_morph_snap_kills_the_flight_and_never_arms_one() {
        let mut morphs = HeightMorphs::default();
        let t0 = Instant::now();
        let ms = |m: u64| t0 + Duration::from_millis(m);
        morphs.resolve_at("composer", 64.0, false, owner(), t0);
        morphs.resolve_at("composer", 136.0, false, owner(), t0);
        // A session switch (snap) commits immediately, mid-flight included.
        assert_eq!(
            morphs.resolve_at("composer", 200.0, true, owner(), ms(50)),
            200.0
        );
        assert_eq!(
            morphs.resolve_at("composer", 64.0, true, owner(), ms(60)),
            64.0
        );
    }

    /// The morph's frames go to the view that hosts the surface.
    ///
    /// A glide is a dozen frames, and the composer that arms one is a view of
    /// its own: notified as the workbench, each step rewrote the sidebar, every
    /// pane and the transcript as well, which is the cost that turns a short
    /// ease-out into a stepping glide.
    #[test]
    fn height_morph_frames_go_to_the_scoped_host_view() {
        let workbench = EntityId::from(3);
        let host = EntityId::from(4);
        let key = "morph_owner_scope";
        resolve_height(key, 64.0, false, workbench);
        resolve_height(key, 136.0, false, workbench);
        assert!(height_morph_in_flight(key));
        // A read inside the host's render hands the morph to the host.
        with_height_owner(host, || {
            let _ = resolve_height(key, 136.0, false, workbench);
        });
        let owner =
            HEIGHT_MORPHS.with(|morphs| morphs.borrow().entries.get(key).map(|entry| entry.owner));
        assert_eq!(owner, Some(host), "the host view drives the glide");
        // Outside the scope the workbench's own id is back in charge.
        let _ = resolve_height(key, 136.0, false, workbench);
        let owner =
            HEIGHT_MORPHS.with(|morphs| morphs.borrow().entries.get(key).map(|entry| entry.owner));
        assert_eq!(owner, Some(workbench), "the scope is restored on exit");
    }

    /// A settled glide is not in flight, so measurement wake-ups resume.
    #[test]
    fn height_morph_reports_flight_only_while_it_travels() {
        let key = "morph_flight_window";
        let owner = owner();
        // First paint commits without a glide.
        resolve_height(key, 64.0, false, owner);
        assert!(!height_morph_in_flight(key));
        resolve_height(key, 136.0, false, owner);
        assert!(height_morph_in_flight(key));
        // A snap (reduced motion, a session switch) lands at once.
        resolve_height(key, 200.0, true, owner);
        assert!(!height_morph_in_flight(key));
    }

    #[test]
    fn height_tick_reports_flight_and_prunes_unread_entries() {
        let mut morphs = HeightMorphs::default();
        let t0 = Instant::now();
        let ms = |m: u64| t0 + Duration::from_millis(m);
        let mut owners = Vec::new();
        let mut tick = |morphs: &mut HeightMorphs, now: Instant| {
            owners.clear();
            morphs.tick_at(now, |owner| owners.push(owner));
            owners.clone()
        };

        morphs.resolve_at("composer", 64.0, false, owner(), t0);
        morphs.resolve_at("composer", 136.0, false, owner(), t0);
        assert_eq!(tick(&mut morphs, ms(50)), vec![owner()]);
        morphs.resolve_at("composer", 136.0, false, owner(), ms(50));
        // Settled: no more frames needed, entry kept for the next change.
        assert!(tick(&mut morphs, ms(200)).is_empty());
        morphs.resolve_at("composer", 136.0, false, owner(), ms(200));
        assert!(morphs.entries.contains_key("composer"));
        // A full lease without a read evicts the entry.
        tick(&mut morphs, ms(700));
        assert!(morphs.entries.is_empty(), "unread entry evicted");
    }

    #[test]
    fn hover_tick_reports_flight_and_prunes() {
        let mut fades = HoverFades::default();
        let t0 = Instant::now();
        let ms = |m: u64| t0 + Duration::from_millis(m);

        fades.set_at("a", true, false, owner(), t0);
        // Mid-flight: the owner is asked for a frame (read each frame).
        assert_eq!(tick_owners(&mut fades, ms(50)), vec![owner()]);
        fades.value_at("a", ms(50));
        assert_eq!(tick_owners(&mut fades, ms(100)), vec![owner()]);
        fades.value_at("a", ms(100));
        // Settled hovered (still read): no more frames needed, entry kept.
        assert!(tick_owners(&mut fades, ms(200)).is_empty());
        fades.value_at("a", ms(200));
        assert_eq!(fades.value_at("a", ms(250)), 1.0);

        // Leave → fades → settles at rest → entry evicted.
        fades.set_at("a", false, false, owner(), ms(250));
        assert_eq!(tick_owners(&mut fades, ms(300)), vec![owner()]);
        fades.value_at("a", ms(300));
        assert!(
            tick_owners(&mut fades, ms(500)).is_empty(),
            "settled at rest"
        );
        assert!(fades.entries.is_empty(), "rest entries are pruned");
    }

    #[test]
    fn hover_tick_evicts_unread_entries() {
        // An element that unmounts mid-hover never sends its leave — a full
        // lease without a read drops the entry so a remount starts clean.
        let mut fades = HoverFades::default();
        let t0 = Instant::now();
        let ms = |m: u64| t0 + Duration::from_millis(m);
        fades.set_at("menu-row", true, false, owner(), t0);
        tick_owners(&mut fades, ms(16));
        fades.value_at("menu-row", ms(16)); // mounted, read
        // Still fresh and mid-flight without further reads: keep frames coming.
        assert_eq!(tick_owners(&mut fades, ms(100)), vec![owner()]);
        // A full lease without any read evicts the entry.
        tick_owners(&mut fades, ms(600));
        assert!(fades.entries.is_empty(), "unread entry evicted");
        assert_eq!(fades.value_at("menu-row", ms(600)), 0.0);
    }

    #[test]
    fn hover_fades_routes_pure_icon_only_to_icon_host_and_skips_owner_ticks() {
        let mut fades = HoverFades::default();
        let t0 = Instant::now();
        let ms = |m: u64| t0 + Duration::from_millis(m);
        let w1 = WindowId::from(1);
        let parent_owner = EntityId::from(100_u64);
        let icon_host = EntityId::from(200_u64);

        fades.register_icon_host(w1, "toolbar:search", icon_host);
        let targets = fades.set_for_window_at(w1, "toolbar:search", true, false, parent_owner, t0);
        assert_eq!(
            targets,
            [Some(icon_host), None],
            "pure-icon hover must notify ONLY the isolated icon host"
        );

        // Parent owner ticks must not schedule parent_owner while only the icon morphs.
        let mut scheduled = Vec::new();
        fades.tick_owner_at(parent_owner, ms(50), |id| scheduled.push(id));
        assert!(scheduled.is_empty(), "tick_owner_at must not wake parent");
        fades.tick_at(ms(50), |id| scheduled.push(id));
        assert!(scheduled.is_empty(), "tick_at must not wake parent");

        // Icon host drives its own frames.
        assert!(fades.tick_icon_host_at(w1, "toolbar:search", ms(50)));
        assert!(fades.icon_value_at("toolbar:search", ms(50)) > 0.0);

        // Sitting hovered well past HOVER_LEASE must NOT evict the cached icon entry.
        fades.tick_at(ms(1_500), |id| scheduled.push(id));
        assert!(
            fades.entries.contains_key("toolbar:search"),
            "hovered cached icon entry must survive past HOVER_LEASE"
        );
        assert!(!fades.tick_icon_host_at(w1, "toolbar:search", ms(1_500)));

        // Leave notifies ONLY icon_host and keeps entry until fade + icon + cooldown finish.
        let leave_targets =
            fades.set_for_window_at(w1, "toolbar:search", false, false, parent_owner, ms(1_500));
        assert_eq!(leave_targets, [Some(icon_host), None]);
        fades.tick_owner_at(parent_owner, ms(1_660), |id| scheduled.push(id));
        assert!(scheduled.is_empty());
        assert!(
            fades.entries.contains_key("toolbar:search"),
            "entry must survive while icon is still animating after fade settles"
        );
        assert!(fades.tick_icon_host_at(w1, "toolbar:search", ms(1_660)));

        // After morph + leave cooldown complete at rest, entry is pruned.
        assert!(!fades.tick_icon_host_at(w1, "toolbar:search", ms(2_000)));
        assert!(
            fades.entries.is_empty(),
            "settled rest entry must prune once icon morph and cooldown end"
        );
    }

    #[test]
    fn hover_fades_routes_dual_use_key_to_both_owner_and_icon_host() {
        let mut fades = HoverFades::default();
        let t0 = Instant::now();
        let ms = |m: u64| t0 + Duration::from_millis(m);
        let w1 = WindowId::from(1);
        let parent_owner = EntityId::from(100_u64);
        let icon_host = EntityId::from(200_u64);

        // Parent reads hover_t(key) before first hover -> marks key as dual-use.
        assert_eq!(fades.value_at("composer:attach", t0), 0.0);
        fades.register_icon_host(w1, "composer:attach", icon_host);

        let targets = fades.set_for_window_at(w1, "composer:attach", true, false, parent_owner, t0);
        assert_eq!(targets, [Some(parent_owner), Some(icon_host)]);

        // Deduped when icon_host == owner.
        assert_eq!(
            fades.notify_targets_for_window(w1, "composer:attach", icon_host),
            [Some(icon_host), None]
        );

        // While color fade is mid-flight, parent_owner is scheduled; once color fade settles
        // at 200ms while the 300ms icon morph continues, parent_owner stops ticking.
        let mut scheduled = Vec::new();
        fades.tick_owner_at(parent_owner, ms(50), |id| scheduled.push(id));
        assert_eq!(scheduled, vec![parent_owner]);
        scheduled.clear();
        fades.tick_owner_at(parent_owner, ms(200), |id| scheduled.push(id));
        assert!(scheduled.is_empty());
        assert!(fades.tick_icon_host_at(w1, "composer:attach", ms(200)));

        // Preserves uses_color_fade across subsequent set_at flips.
        let leave_targets =
            fades.set_for_window_at(w1, "composer:attach", false, false, parent_owner, ms(400));
        assert_eq!(leave_targets, [Some(parent_owner), Some(icon_host)]);
    }

    #[test]
    fn hover_fades_routes_independently_per_window_and_enforces_capacity_bounds() {
        let mut fades = HoverFades::default();
        let w1 = WindowId::from(1);
        let w2 = WindowId::from(2);
        let w3 = WindowId::from(3);
        let parent_owner = EntityId::from(10_u64);
        let icon_w1 = EntityId::from(21_u64);
        let icon_w2 = EntityId::from(22_u64);
        let icon_w1_updated = EntityId::from(29_u64);

        fades.register_icon_host(w1, "shared:icon", icon_w1);
        fades.register_icon_host(w2, "shared:icon", icon_w2);
        assert_eq!(
            fades.notify_targets_for_window(w1, "shared:icon", parent_owner),
            [Some(icon_w1), None]
        );
        assert_eq!(
            fades.notify_targets_for_window(w2, "shared:icon", parent_owner),
            [Some(icon_w2), None]
        );
        assert_eq!(
            fades.notify_targets_for_window(w3, "shared:icon", parent_owner),
            [Some(parent_owner), None]
        );

        // Updating an existing WindowId replaces its EntityId in place.
        fades.register_icon_host(w1, "shared:icon", icon_w1_updated);
        assert_eq!(fades.icon_hosts["shared:icon"].len(), 2);
        assert_eq!(
            fades.icon_host_for_window(w1, "shared:icon"),
            Some(icon_w1_updated)
        );

        // Per-key window count stays bounded to MAX_ICON_HOST_WINDOWS_PER_KEY.
        for idx in 3..=8u64 {
            fades.register_icon_host(WindowId::from(idx), "shared:icon", EntityId::from(idx + 50));
        }
        assert!(fades.icon_hosts["shared:icon"].len() <= MAX_ICON_HOST_WINDOWS_PER_KEY);

        // Total icon_hosts keys stay bounded to MAX_HOVER_ICON_HOSTS and keep newest keys.
        for i in 0..(MAX_HOVER_ICON_HOSTS + 128) {
            fades.register_icon_host(w1, &format!("scroll-key:{i}"), EntityId::from(i as u64 + 1));
        }
        assert!(fades.icon_hosts.len() <= MAX_HOVER_ICON_HOSTS);
        let last_key = format!("scroll-key:{}", MAX_HOVER_ICON_HOSTS + 127);
        assert!(fades.icon_host_for_window(w1, &last_key).is_some());

        // color_fade_keys stays bounded to MAX_COLOR_FADE_KEYS and keeps newest keys.
        let now = Instant::now();
        for i in 0..(MAX_COLOR_FADE_KEYS + 128) {
            let _ = fades.value_at(&format!("fade-key:{i}"), now);
        }
        assert!(fades.color_fade_keys.len() <= MAX_COLOR_FADE_KEYS);
        let last_fade = format!("fade-key:{}", MAX_COLOR_FADE_KEYS + 127);
        assert!(fades.uses_color_fade(&last_fade));
    }

    #[test]
    fn mix_endpoints_and_transparent_blend() {
        let rest = Hsla {
            h: 0.0,
            s: 0.0,
            l: 0.235,
            a: 1.0,
        };
        let hover = Hsla {
            h: 0.0,
            s: 0.0,
            l: 0.29,
            a: 1.0,
        };
        assert_eq!(mix(rest, hover, 0.0), rest);
        assert_eq!(mix(rest, hover, 1.0), hover);
        assert_eq!(mix(rest, hover, -1.0), rest, "t clamps low");
        assert_eq!(mix(rest, hover, 2.0), hover, "t clamps high");

        // Opaque blend: lightness moves monotonically between the endpoints.
        let mid = mix(rest, hover, 0.5);
        assert!(mid.l > rest.l && mid.l < hover.l, "mid lightness {}", mid.l);

        // Transparent → wash: alpha ramps, hue stays the wash's (premultiplied
        // — never a darkened grey mid-fade).
        let wash = Hsla {
            h: 0.0,
            s: 0.0,
            l: 1.0,
            a: 0.06,
        };
        let half = mix(
            Hsla {
                h: 0.0,
                s: 0.0,
                l: 0.0,
                a: 0.0,
            },
            wash,
            0.5,
        );
        assert!((half.a - 0.03).abs() < 1e-4, "alpha midpoint {}", half.a);
        let half_rgba = Rgba::from(half);
        assert!(
            half_rgba.r > 0.99 && half_rgba.g > 0.99 && half_rgba.b > 0.99,
            "white wash keeps its hue: {half_rgba:?}"
        );
    }

    #[test]
    fn hover_track_snaps_on_entry_glides_between_rows_and_fades_in_place() {
        let mut tracks = HoverTracks::default();
        let t0 = Instant::now();
        let ms = |m: u64| t0 + Duration::from_millis(m);
        let row_a = HoverTrackRect {
            x: 12.0,
            y: 40.0,
            width: 220.0,
            height: 32.0,
            radius: 8.0,
        };
        let row_b = HoverTrackRect {
            x: 12.0,
            y: 74.0,
            width: 220.0,
            height: 32.0,
            radius: 8.0,
        };
        let row_c = HoverTrackRect {
            x: 12.0,
            y: 108.0,
            width: 220.0,
            height: 32.0,
            radius: 8.0,
        };

        // 1. First entry snaps geometry immediately and fades opacity in.
        tracks.enter_row_at("nav", "a", false, false, owner(), t0);
        tracks.begin_frame_at("nav", false, t0);
        tracks.record_row_bounds_at("nav", "a", row_a, false, false, t0);
        let sample = tracks.sample_paint_at("nav", false, ms(80)).unwrap();
        let (rect, alpha) = sample.painted.expect("highlight should be fading in");
        assert_eq!(rect, row_a, "first entry must snap straight to row_a");
        assert!(alpha > 0.1 && alpha < 0.99, "mid fade-in alpha {alpha}");
        assert_eq!(sample.next_owner, Some(owner()));

        // Settled at row_a.
        let sample = tracks.sample_paint_at("nav", false, ms(200)).unwrap();
        let (rect, alpha) = sample.painted.unwrap();
        assert_eq!(rect, row_a);
        assert!((alpha - 1.0).abs() < 1e-4);
        assert_eq!(sample.next_owner, None);

        // 2. Crossing a short gap (<48ms) into row_b glides smoothly with no fade dip.
        tracks.leave_row_at("nav", "a", false, owner(), ms(210));
        tracks.enter_row_at("nav", "b", false, false, owner(), ms(225));
        tracks.begin_frame_at("nav", false, ms(225));
        tracks.record_row_bounds_at("nav", "b", row_b, false, false, ms(225));
        let sample = tracks.sample_paint_at("nav", false, ms(265)).unwrap();
        let (rect, alpha) = sample.painted.unwrap();
        assert!(
            rect.y > row_a.y && rect.y < row_b.y,
            "pill should be gliding between row_a and row_b: y={}",
            rect.y
        );
        assert!(
            (alpha - 1.0).abs() < 1e-4,
            "opacity stays steady across gap"
        );
        assert_eq!(sample.next_owner, Some(owner()));

        // Settled at row_b.
        let sample = tracks.sample_paint_at("nav", false, ms(450)).unwrap();
        assert_eq!(sample.painted.unwrap().0, row_b);

        // 3. Same-row scroll shifts geometry immediately without restarting a slide.
        let row_b_scrolled = HoverTrackRect {
            y: row_b.y - 24.0,
            ..row_b
        };
        tracks.begin_frame_at("nav", false, ms(460));
        tracks.record_row_bounds_at("nav", "b", row_b_scrolled, false, false, ms(460));
        let sample = tracks.sample_paint_at("nav", false, ms(460)).unwrap();
        assert_eq!(sample.painted.unwrap().0, row_b_scrolled);
        assert_eq!(
            sample.next_owner, None,
            "scroll sync must not schedule slide frames"
        );

        // 4. Hovering an active row (owns_fill = true) steps opacity aside while
        //    staying anchored, so moving onto row_c glides out from it.
        tracks.enter_row_at("nav", "b", true, false, owner(), ms(500));
        tracks.begin_frame_at("nav", false, ms(500));
        tracks.record_row_bounds_at("nav", "b", row_b, true, false, ms(500));
        let sample = tracks.sample_paint_at("nav", false, ms(700)).unwrap();
        assert!(
            sample.painted.is_none(),
            "pill stays hidden over active row"
        );

        tracks.enter_row_at("nav", "c", false, false, owner(), ms(710));
        tracks.begin_frame_at("nav", false, ms(710));
        tracks.record_row_bounds_at("nav", "c", row_c, false, false, ms(710));
        let sample = tracks.sample_paint_at("nav", false, ms(750)).unwrap();
        let (rect, alpha) = sample.painted.unwrap();
        assert!(
            rect.y > row_b.y && rect.y < row_c.y,
            "moving off active row should glide out from it: y={}",
            rect.y
        );
        assert!(alpha > 0.0 && alpha < 1.0);

        // 5. Leaving container fades out in place; re-entering later snaps.
        let sample = tracks.sample_paint_at("nav", false, ms(950)).unwrap();
        assert_eq!(sample.painted.unwrap().0, row_c);
        tracks.set_container_hovered_at("nav", false, false, owner(), ms(960));
        let sample = tracks.sample_paint_at("nav", false, ms(1_020)).unwrap();
        let (rect, alpha) = sample.painted.unwrap();
        assert_eq!(rect, row_c, "fade-out must stay anchored in place");
        assert!(alpha > 0.0 && alpha < 1.0);
        assert_eq!(sample.next_owner, Some(owner()));

        // Re-entering at row_a after leaving must snap rather than gliding from row_c.
        tracks.enter_row_at("nav", "a", false, false, owner(), ms(1_200));
        tracks.begin_frame_at("nav", false, ms(1_200));
        tracks.record_row_bounds_at("nav", "a", row_a, false, false, ms(1_200));
        let sample = tracks.sample_paint_at("nav", false, ms(1_220)).unwrap();
        assert_eq!(
            sample.painted.unwrap().0,
            row_a,
            "re-entering from outside must snap directly to row_a"
        );

        // Leaving and re-entering the same row must still clear snap_next_rect
        // so moving onward to row_b glides instead of snapping.
        tracks.set_container_hovered_at("nav", false, false, owner(), ms(1_400));
        tracks.enter_row_at("nav", "a", false, false, owner(), ms(1_600));
        tracks.begin_frame_at("nav", false, ms(1_600));
        tracks.record_row_bounds_at("nav", "a", row_a, false, false, ms(1_600));
        tracks.enter_row_at("nav", "b", false, false, owner(), ms(1_650));
        tracks.begin_frame_at("nav", false, ms(1_650));
        tracks.record_row_bounds_at("nav", "b", row_b, false, false, ms(1_650));
        let sample = tracks.sample_paint_at("nav", false, ms(1_690)).unwrap();
        let (rect, _) = sample.painted.unwrap();
        assert!(
            rect.y > row_a.y && rect.y < row_b.y,
            "re-entering the same row must still glide to the next row: y={}",
            rect.y
        );
    }

    #[test]
    fn decoupled_hover_track_glides_from_known_rows_notifying_only_backdrop_owner() {
        let mut tracks = HoverTracks::default();
        let t0 = Instant::now();
        let ms = |m: u64| t0 + Duration::from_millis(m);
        let list_owner = EntityId::from(10_u64);
        let backdrop_owner = EntityId::from(20_u64);
        let row_a = HoverTrackRect {
            x: 12.0,
            y: 40.0,
            width: 220.0,
            height: 32.0,
            radius: 8.0,
        };
        let row_b = HoverTrackRect {
            x: 12.0,
            y: 74.0,
            width: 220.0,
            height: 32.0,
            radius: 8.0,
        };

        tracks.register_backdrop_owner_at("sidebar", backdrop_owner, t0);

        // Initial list prepaint measures every visible row once.
        tracks.begin_rows_frame_at("sidebar", list_owner, false, t0);
        tracks.record_row_bounds_at("sidebar", "a", row_a, false, false, t0);
        tracks.record_row_bounds_at("sidebar", "b", row_b, false, false, t0);

        // Hovering row_a while the list remains cached notifies only backdrop_owner
        // and snaps directly to row_a from cached bounds.
        let notified = tracks.enter_row_at("sidebar", "a", false, false, list_owner, ms(10));
        assert_eq!(notified, backdrop_owner);
        tracks.begin_frame_at("sidebar", false, ms(10));
        let sample = tracks.sample_paint_at("sidebar", false, ms(200)).unwrap();
        assert_eq!(sample.painted.unwrap().0, row_a);
        assert_eq!(sample.next_owner, None);

        // Moving to row_b without rebuilding/prepainting the list notifies only
        // backdrop_owner and glides smoothly across backdrop-only frames.
        let notified = tracks.enter_row_at("sidebar", "b", false, false, list_owner, ms(210));
        assert_eq!(notified, backdrop_owner);
        tracks.begin_frame_at("sidebar", false, ms(250));
        let sample = tracks.sample_paint_at("sidebar", false, ms(250)).unwrap();
        let (rect, alpha) = sample.painted.expect("gliding pill must remain visible");
        assert!(
            rect.y > row_a.y && rect.y < row_b.y,
            "decoupled glide should interpolate between cached rows: y={}",
            rect.y
        );
        assert!((alpha - 1.0).abs() < 1e-4);
        assert_eq!(sample.next_owner, Some(backdrop_owner));

        // Leaving container and sitting idle past lease preserves backdrop_owner
        // and cached row bounds for the next hover entry.
        let notified =
            tracks.set_container_hovered_at("sidebar", false, false, list_owner, ms(500));
        assert_eq!(notified, Some(backdrop_owner));
        let mut scheduled = Vec::new();
        tracks.tick_at(ms(60_000), |id| scheduled.push(id));
        assert!(scheduled.is_empty());
        let notified = tracks.enter_row_at("sidebar", "a", false, false, list_owner, ms(60_010));
        assert_eq!(notified, backdrop_owner);
        let sample = tracks
            .sample_paint_at("sidebar", false, ms(60_200))
            .unwrap();
        assert_eq!(sample.painted.unwrap().0, row_a);

        // If a subsequent list prepaint scrolls row_a out of view, the pill
        // detects the missing row on paint and fades out over subsequent frames.
        tracks.begin_rows_frame_at("sidebar", list_owner, false, ms(60_300));
        tracks.record_row_bounds_at("sidebar", "b", row_b, false, false, ms(60_300));
        let start_fade = tracks
            .sample_paint_at("sidebar", false, ms(60_300))
            .unwrap();
        assert_eq!(start_fade.next_owner, Some(backdrop_owner));
        tracks.begin_frame_at("sidebar", false, ms(60_360));
        let sample = tracks
            .sample_paint_at("sidebar", false, ms(60_360))
            .unwrap();
        assert!(sample.painted.unwrap().1 < 1.0);
        assert_eq!(sample.next_owner, Some(backdrop_owner));
    }
}
