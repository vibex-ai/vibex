//! The kit's shimmering label, capped at the app's repeating-animation budget.
//!
//! `gpui_component::shimmer::ShimmerText` repeats a `with_animation` sweep with
//! no frame cap, so a running session's title asks the window for a frame on
//! every display refresh for as long as it is mounted. The status mark beside
//! it is capped at 30fps, but that cap cannot lower the window's frame rate
//! while the title is still asking for 60.
//!
//! This is the same component — same layout owner, masks, theme color, spread
//! and reduced-motion behavior — with [`SHIMMER_MAX_FPS`] set. It is a local
//! fork of gpui-component 0.9.1 for the same reason [`crate::spinner`] is one:
//! the app owns a single repeating-animation budget, and a kit component that
//! does not know it would otherwise spend twice the frames. Remove this fork
//! once the kit exposes a frame cap (or caps the sweep itself).

use std::time::Duration;

use gpui::{
    Animation, App, Bounds, Element, ElementId, GlobalElementId, Hsla, InspectorElementId,
    IntoElement, LayoutId, LineLayout, ParentElement as _, Pixels, Point, RenderOnce, SharedString,
    StyleRefinement, Styled, StyledText, TextAlign, Window, WrapBoundary, div, point, px,
};
use gpui_component::{ActiveTheme as _, Colorize as _, StyledExt as _};

use crate::motion;

/// Frames per second a running label's sweep is sampled at.
///
/// Every `ShimmerText` renders inside an isolated `.cached()` animated host
/// (`motion::animated_host_cached`) and paints each glyph in a single pass
/// without `paint_layer` or 12-layer `ContentMask` overdraw. Sampling at 60fps
/// on GPUI's shared `synced_animation_epoch` grid keeps character light sweeps
/// velvety smooth on 60–144Hz displays while spending ~6× fewer GPU glyph draws
/// per second than the previous 30fps × 13-pass implementation.
pub(crate) const SHIMMER_MAX_FPS: f32 = 60.0;

/// Fraction of one shimmer cycle spent actively sweeping across the label; the
/// remaining 12% sits quietly at rest so the light always exits completely
/// before re-entering on the left with zero loop seam.
const SHIMMER_ACTIVE_FRACTION: f32 = 0.88;
const DEFAULT_SHIMMER_SPREAD: f32 = 0.3;
/// Physical half-width bounds (px) for standalone relative shimmer bands so
/// short words stay proportional while wide file paths keep a crisp focused beam.
const MIN_RELATIVE_HALF_WIDTH_PX: f32 = 24.0;
const MAX_RELATIVE_HALF_WIDTH_PX: f32 = 120.0;
/// Lightness difference below which a highlight would be indistinguishable from the text.
const MIN_HIGHLIGHT_LIGHTNESS_GAP: f32 = 0.1;

/// The shimmer highlight half-width.
///
/// A relative spread follows the text width, keeping short and long labels
/// proportionally lit. An absolute spread keeps the band the same physical
/// width across labels, the way a fixed gradient would.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ShimmerSpread {
    /// Half-width as a fraction of the text width.
    Relative(f32),
    /// Half-width as a fixed length.
    Absolute(Pixels),
}

impl Default for ShimmerSpread {
    fn default() -> Self {
        Self::Relative(DEFAULT_SHIMMER_SPREAD)
    }
}

impl From<f32> for ShimmerSpread {
    fn from(fraction: f32) -> Self {
        Self::Relative(fraction)
    }
}

impl From<Pixels> for ShimmerSpread {
    fn from(length: Pixels) -> Self {
        Self::Absolute(length)
    }
}

/// The appearance and timing of a reusable text shimmer.
///
/// By default, the highlight's half-width spans 30% of the text width and
/// completes one left-to-right sweep every two seconds. Its color follows the
/// current text color and active theme.
#[derive(Clone, Copy, Debug)]
pub struct ShimmerStyle {
    duration: Duration,
    highlight_color: Option<Hsla>,
    spread: ShimmerSpread,
    sweep_segment: (f32, f32),
    reverse: bool,
    once: bool,
}

impl ShimmerStyle {
    /// Create a theme-aware shimmer with the default timing and spread.
    pub fn new() -> Self {
        Self::default()
    }

    /// Set the duration of one complete sweep.
    ///
    /// A zero duration is clamped to one millisecond.
    pub fn duration(mut self, duration: Duration) -> Self {
        self.duration = duration.max(Duration::from_millis(1));
        self
    }

    /// Replace the theme-aware highlight with an explicit color.
    pub fn highlight_color(mut self, color: impl Into<Hsla>) -> Self {
        self.highlight_color = Some(color.into());
        self
    }

    /// Set the highlight half-width.
    ///
    /// An `f32` is a fraction of the text width; finite values are clamped to
    /// the inclusive `0.05..=1.0` range and the default is `0.3`. A [`Pixels`]
    /// value is an absolute half-width with a one-pixel minimum. Non-finite
    /// values leave the existing spread unchanged.
    pub fn spread(mut self, spread: impl Into<ShimmerSpread>) -> Self {
        match spread.into() {
            ShimmerSpread::Relative(fraction) if fraction.is_finite() => {
                self.spread = ShimmerSpread::Relative(fraction.clamp(0.05, 1.));
            }
            ShimmerSpread::Absolute(length) if length.as_f32().is_finite() => {
                self.spread = ShimmerSpread::Absolute(length.max(px(1.)));
            }
            _ => {}
        }
        self
    }

    /// Restrict this label to a normalized `[start, end]` slice of a shared
    /// multi-part row sweep (e.g., an activity row's action verb flowing
    /// seamlessly into its target label on the same synced clock).
    pub fn sweep_segment(mut self, start: f32, end: f32) -> Self {
        if start.is_finite() && end.is_finite() {
            let start = start.clamp(0.0, 1.0);
            let end = end.clamp(0.0, 1.0);
            if end > start + 0.01 {
                self.sweep_segment = (start, end);
            }
        }
        self
    }

    /// Set whether the highlight should move from right to left.
    pub fn reverse(mut self, reverse: bool) -> Self {
        self.reverse = reverse;
        self
    }

    /// Set whether the highlight should complete one sweep instead of looping.
    pub fn once(mut self, once: bool) -> Self {
        self.once = once;
        self
    }

    pub(crate) fn animation(self) -> Animation {
        loading_animation(self.duration, self.once)
    }
}

impl Default for ShimmerStyle {
    fn default() -> Self {
        Self {
            duration: Duration::from_secs(2),
            highlight_color: None,
            spread: ShimmerSpread::default(),
            sweep_segment: (0.0, 1.0),
            reverse: false,
            once: false,
        }
    }
}

/// Text with a smooth, theme-aware loading highlight.
///
/// Font, color, weight, wrapping, and truncation are inherited from the parent
/// unless overridden through [`Styled`]. When the system requests reduced
/// motion, the text stays visible without requesting animation frames.
///
/// ```ignore
/// ShimmerText::new("Thinking…")
///     .duration(Duration::from_secs(3))
///     .spread(0.4)
/// ```
#[derive(IntoElement)]
pub struct ShimmerText {
    text: SharedString,
    style: StyleRefinement,
    shimmer_style: ShimmerStyle,
    id: Option<ElementId>,
    debug_selector: Option<SharedString>,
}

impl ShimmerText {
    /// Create animated text with the default theme-aware shimmer.
    pub fn new(text: impl Into<SharedString>) -> Self {
        Self {
            text: text.into(),
            style: StyleRefinement::default(),
            shimmer_style: ShimmerStyle::default(),
            id: None,
            debug_selector: None,
        }
    }

    /// Set an explicit animation identity when sibling labels are identical.
    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// Apply a reusable shimmer appearance and timing configuration.
    pub fn with_shimmer_style(mut self, style: ShimmerStyle) -> Self {
        self.shimmer_style = style;
        self
    }

    /// Set the duration of one complete sweep.
    pub fn duration(mut self, duration: Duration) -> Self {
        self.shimmer_style = self.shimmer_style.duration(duration);
        self
    }

    /// Replace the theme-aware highlight with an explicit color.
    pub fn highlight_color(mut self, color: impl Into<Hsla>) -> Self {
        self.shimmer_style = self.shimmer_style.highlight_color(color);
        self
    }

    /// Set the relative or absolute highlight half-width; the default is `0.3`.
    pub fn spread(mut self, spread: impl Into<ShimmerSpread>) -> Self {
        self.shimmer_style = self.shimmer_style.spread(spread);
        self
    }

    /// Restrict this label to a normalized `[start, end]` slice of a shared
    /// multi-part row sweep so adjacent labels share one unbroken light wave.
    pub fn sweep_segment(mut self, start: f32, end: f32) -> Self {
        self.shimmer_style = self.shimmer_style.sweep_segment(start, end);
        self
    }

    /// Set whether the highlight should move from right to left.
    pub fn reverse(mut self, reverse: bool) -> Self {
        self.shimmer_style = self.shimmer_style.reverse(reverse);
        self
    }

    /// Set whether the highlight should complete one sweep instead of looping.
    pub fn once(mut self, once: bool) -> Self {
        self.shimmer_style = self.shimmer_style.once(once);
        self
    }

    /// Name the label for a test that asks whether the sweep is mounted.
    ///
    /// The container is the same element either way; only the debug selector
    /// changes, so a test can observe the animated state without a pixel
    /// comparison.
    pub fn debug_selector(mut self, selector: impl Into<SharedString>) -> Self {
        self.debug_selector = Some(selector.into());
        self
    }
}

impl Styled for ShimmerText {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for ShimmerText {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = self.id.unwrap_or_else(|| self.text.clone().into());
        let container = div().min_w_0().refine_style(&self.style);

        if cx.reduce_motion() {
            return container
                .child(StyledText::new(self.text))
                .into_any_element();
        }

        // The selector marks the animated state only: a label that renders
        // static under reduced motion must not look mounted to a test.
        let selector = self.debug_selector.clone();
        let tokens = cx.theme().semantic_tokens();
        let reverse = self.shimmer_style.reverse;
        let text = self.text;
        let highlight_color = self.shimmer_style.highlight_color;
        let spread = self.shimmer_style.spread;
        let sweep_segment = self.shimmer_style.sweep_segment;
        let background = tokens.colors.background;
        let foreground = tokens.colors.foreground;
        let dark = cx.theme().is_dark();
        let animation = self.shimmer_style.animation();

        // The sweep rides a `.cached()` view of its own so `gpui-fast`'s
        // `splice_cached` repaints only the label inside `.cached()` parents
        // (`SidebarView`, `TimelineSurfaceView`, `ChildAgentRailView`). Because
        // a `.cached()` view lays out without measuring children, a zero-paint
        // `ShimmerLayoutSizer` keeps the exact intrinsic text size, wrapping,
        // and truncation in flow while the cached host paints over `inset_0()`.
        // Key the cached host by `id` alone (not `text`) so live label updates
        // reuse the same entity instead of recreating it and hitching mid-sweep.
        let sizer_text = text.clone();
        let key = ElementId::NamedChild(
            std::sync::Arc::new(id.clone()),
            SharedString::from("shimmer-host"),
        );
        let overlay = motion::animated_host_cached(
            window,
            cx,
            key,
            StyleRefinement::default().absolute().inset_0(),
            motion::AnimatedHost::new(
                StyleRefinement::default().size_full().min_w_0(),
                selector,
                id,
                animation,
                move |phase| {
                    ShimmerGlyphs {
                        text: StyledText::new(text.clone()),
                        highlight_color,
                        background,
                        foreground,
                        dark,
                        spread,
                        sweep_segment,
                        reverse,
                        phase,
                    }
                    .into_any_element()
                },
            ),
        );

        container
            .relative()
            .child(ShimmerLayoutSizer(StyledText::new(sizer_text)))
            .child(overlay)
            .into_any_element()
    }
}

/// Reserves the exact intrinsic layout bounds of `StyledText` without emitting
/// any paint primitives, allowing a `.cached()` shimmer overlay to fill the
/// resulting box via `absolute().inset_0()`.
struct ShimmerLayoutSizer(StyledText);

impl Element for ShimmerLayoutSizer {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        global_id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        self.0.request_layout(global_id, inspector_id, window, cx)
    }

    fn prepaint(
        &mut self,
        global_id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.0
            .prepaint(global_id, inspector_id, bounds, layout, window, cx);
    }

    fn paint(
        &mut self,
        _global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _layout: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        _window: &mut Window,
        _cx: &mut App,
    ) {
    }
}

/// Paint glyphs laid out by `StyledText` in a single pass with a smooth
/// continuous per-glyph Oklab shimmer wave.
///
/// Keeping `StyledText` as the layout owner preserves wrapping, truncation,
/// inherited typography, and GPUI's glyph cache. Painting each glyph once at
/// its exact raised-cosine wave color eliminates the vertical Mach-banding
/// seams, antialiased fringe thickening, and 12× overdraw of nested content
/// masks.
struct ShimmerGlyphs {
    text: StyledText,
    highlight_color: Option<Hsla>,
    background: Hsla,
    foreground: Hsla,
    dark: bool,
    spread: ShimmerSpread,
    sweep_segment: (f32, f32),
    reverse: bool,
    phase: f32,
}

impl ShimmerGlyphs {
    fn paint_shimmered(
        &self,
        bounds: Bounds<Pixels>,
        travel: f32,
        window: &mut Window,
        cx: &mut App,
    ) {
        let base_color = window.text_style().color;
        let peak_color = shimmer_peak_color(
            base_color,
            self.background,
            self.foreground,
            self.dark,
            self.highlight_color,
        );
        let layout = self.text.layout();
        let _ = layout.paint_background(window, cx);

        let line_height = layout.line_height();
        let text_align = window.text_style().text_align;
        let content_mask = window.content_mask().bounds;
        let (seg_start, seg_end) = self.sweep_segment;
        let seg_span = (seg_end - seg_start).max(0.01);
        let coordinated = seg_start > 0.0 || seg_end < 1.0;
        let mut line_origin = bounds.origin;

        for wrapped_line in layout.line_layouts() {
            let line = &wrapped_line.unwrapped_layout;
            let baseline_offset = point(
                px(0.),
                (line_height - line.ascent - line.descent) / 2. + line.ascent,
            );
            let mut wraps = wrapped_line.wrap_boundaries.iter().peekable();
            let mut sub_line_start_pos_x = px(0.);
            let mut sub_line_end_pos_x = wraps
                .peek()
                .map(|wrap| line.runs[wrap.run_ix].glyphs[wrap.glyph_ix].position.x)
                .unwrap_or(line.width);
            let mut sub_line_origin_x = shimmer_aligned_origin_x(
                line_origin,
                bounds.size.width,
                sub_line_start_pos_x,
                text_align,
                line,
                wraps.peek().copied(),
            );
            let mut sub_line_width = (sub_line_end_pos_x - sub_line_start_pos_x)
                .min(bounds.size.width)
                .max(px(1.));
            let (mut half_u, mut center_u) = shimmer_line_wave(
                sub_line_width.as_f32(),
                self.spread,
                seg_span,
                coordinated,
                travel,
            );
            let mut glyph_origin = point(sub_line_origin_x, line_origin.y);
            let mut previous_glyph_position = Point::default();

            for (run_index, run) in line.runs.iter().enumerate() {
                let glyph_size = cx
                    .text_system()
                    .bounding_box(run.font_id, line.font_size)
                    .size;

                for (glyph_index, glyph) in run.glyphs.iter().enumerate() {
                    glyph_origin.x += glyph.position.x - previous_glyph_position.x;

                    if wraps.peek().is_some_and(|wrap| {
                        wrap.run_ix == run_index && wrap.glyph_ix == glyph_index
                    }) {
                        wraps.next();
                        sub_line_start_pos_x = glyph.position.x;
                        sub_line_end_pos_x = wraps
                            .peek()
                            .map(|wrap| line.runs[wrap.run_ix].glyphs[wrap.glyph_ix].position.x)
                            .unwrap_or(line.width);
                        sub_line_origin_x = shimmer_aligned_origin_x(
                            line_origin,
                            bounds.size.width,
                            sub_line_start_pos_x,
                            text_align,
                            line,
                            wraps.peek().copied(),
                        );
                        sub_line_width = (sub_line_end_pos_x - sub_line_start_pos_x)
                            .min(bounds.size.width)
                            .max(px(1.));
                        (half_u, center_u) = shimmer_line_wave(
                            sub_line_width.as_f32(),
                            self.spread,
                            seg_span,
                            coordinated,
                            travel,
                        );
                        glyph_origin.x = sub_line_origin_x;
                        glyph_origin.y += line_height;
                    }

                    previous_glyph_position = glyph.position;

                    let glyph_bounds = Bounds::new(glyph_origin, glyph_size);
                    if !glyph_bounds.intersects(&content_mask) {
                        continue;
                    }

                    let paint_origin =
                        glyph_origin + baseline_offset + point(px(0.), glyph.position.y);

                    if glyph.is_emoji {
                        let _ =
                            window.paint_emoji(paint_origin, run.font_id, glyph.id, line.font_size);
                        continue;
                    }

                    let next_x = next_glyph_x_on_subline(
                        line,
                        run_index,
                        glyph_index,
                        wraps.peek().copied(),
                        sub_line_end_pos_x,
                    );
                    let advance = if next_x > glyph.position.x {
                        (next_x - glyph.position.x).clamp(px(2.), glyph_size.width * 1.5)
                    } else {
                        (glyph_size.width * 0.5).max(px(2.))
                    };
                    let glyph_center_x = glyph_origin.x + advance * 0.5;
                    let local_u = ((glyph_center_x - sub_line_origin_x).as_f32()
                        / sub_line_width.as_f32())
                    .clamp(0.0, 1.0);
                    let global_u = seg_start + local_u * seg_span;
                    let intensity = shimmer_wave_intensity((global_u - center_u) / half_u);
                    let color = shimmer_glyph_color(base_color, peak_color, intensity);

                    let _ = window.paint_glyph(
                        paint_origin,
                        run.font_id,
                        glyph.id,
                        line.font_size,
                        color,
                    );
                }
            }

            line_origin.y += wrapped_line.size(line_height).height;
        }
    }
}

impl Element for ShimmerGlyphs {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        global_id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        self.text
            .request_layout(global_id, inspector_id, window, cx)
    }

    fn prepaint(
        &mut self,
        global_id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.text
            .prepaint(global_id, inspector_id, bounds, layout, window, cx);
    }

    fn paint(
        &mut self,
        global_id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        if bounds.size.width <= px(0.) || bounds.size.height <= px(0.) {
            self.text.paint(
                global_id,
                inspector_id,
                bounds,
                layout,
                prepaint,
                window,
                cx,
            );
            return;
        }
        let Some(progress) = shimmer_active_progress(self.phase) else {
            self.text.paint(
                global_id,
                inspector_id,
                bounds,
                layout,
                prepaint,
                window,
                cx,
            );
            return;
        };
        let travel = if self.reverse {
            1.0 - progress
        } else {
            progress
        };
        self.paint_shimmered(bounds, travel, window, cx);
    }
}

pub(crate) fn loading_animation(duration: Duration, once: bool) -> Animation {
    if once {
        Animation::new(duration).with_max_fps(SHIMMER_MAX_FPS)
    } else {
        motion::synced_repeating_animation(duration, SHIMMER_MAX_FPS)
    }
}

/// Maps raw animation phase (`0.0..=1.0`) to smooth active sweep travel
/// (`0.0..=1.0`), returning `None` during the brief quiet rest beat at the end
/// of the loop so the wave always clears completely before repeating.
fn shimmer_active_progress(phase: f32) -> Option<f32> {
    if !phase.is_finite() || phase < 0.0 || phase >= SHIMMER_ACTIVE_FRACTION {
        return None;
    }
    let t = (phase / SHIMMER_ACTIVE_FRACTION).clamp(0.0, 1.0);
    let smooth = t * t * (3.0 - 2.0 * t);
    Some(t * 0.85 + smooth * 0.15)
}

/// Smooth C² raised-cosine bell curve: `1.0` at center (`d == 0`), easing with
/// zero slope to `0.0` at `|d| >= 1.0` (no hard edge cliff or Mach banding).
fn shimmer_wave_intensity(normalized_distance: f32) -> f32 {
    let d = normalized_distance.abs();
    if !d.is_finite() || d >= 1.0 {
        return 0.0;
    }
    let hann = 0.5 * (1.0 + (d * std::f32::consts::PI).cos());
    hann.powf(1.15)
}

/// Resolves `(half_width_u, center_u)` in normalized `[0, 1]` sweep space for a
/// visual line of `line_width` pixels.
fn shimmer_line_wave(
    line_width: f32,
    spread: ShimmerSpread,
    seg_span: f32,
    coordinated: bool,
    travel: f32,
) -> (f32, f32) {
    let width = line_width.max(1.0);
    let half_u = if coordinated {
        match spread {
            ShimmerSpread::Relative(fraction) => (fraction * 0.68).clamp(0.14, 0.36),
            ShimmerSpread::Absolute(length) => {
                let virtual_row_width = (width / seg_span.max(0.01)).max(1.0);
                (length.as_f32() / virtual_row_width).clamp(0.08, 0.45)
            }
        }
    } else {
        let half_px = match spread {
            ShimmerSpread::Relative(fraction) => {
                let min_px = (width * 0.75).min(MIN_RELATIVE_HALF_WIDTH_PX);
                (width * fraction).clamp(min_px, MAX_RELATIVE_HALF_WIDTH_PX)
            }
            ShimmerSpread::Absolute(length) => length.as_f32().max(1.0),
        };
        (half_px / width).max(0.05)
    };
    let pad_u = half_u * 1.10 + 0.04;
    let center_u = travel.mul_add(1.0 + pad_u * 2.0, -pad_u);
    (half_u, center_u)
}

fn shimmer_peak_color(
    text: Hsla,
    background: Hsla,
    foreground: Hsla,
    dark: bool,
    override_color: Option<Hsla>,
) -> Hsla {
    if let Some(color) = override_color {
        return color;
    }
    if (foreground.l - text.l).abs() >= MIN_HIGHLIGHT_LIGHTNESS_GAP {
        // Muted labels sweep strongly toward foreground ink: bright silver-white
        // on dark surfaces, crisp deep ink on light surfaces (never washing out).
        let base_weight = if dark { 0.15 } else { 0.18 };
        let mut peak = text.mix_oklab(foreground, base_weight);
        peak.a = text.a.max(foreground.a * 0.92);
        peak
    } else {
        // Text already at foreground lightness sweeps gently toward a sheen of
        // the canvas opposite without losing legibility.
        let base_weight = if dark { 0.55 } else { 0.48 };
        let mut peak = text.mix_oklab(background, base_weight);
        peak.a = text.a;
        peak
    }
}

fn shimmer_glyph_color(base: Hsla, peak: Hsla, intensity: f32) -> Hsla {
    let intensity = intensity.clamp(0.0, 1.0);
    if intensity <= 0.002 {
        return base;
    }
    if intensity >= 0.998 {
        return peak;
    }
    // `Colorize::mix_oklab(other, factor)` weights `self` by `factor` and
    // `other` by `1.0 - factor`.
    base.mix_oklab(peak, 1.0 - intensity)
}

fn next_glyph_x_on_subline(
    line: &LineLayout,
    run_index: usize,
    glyph_index: usize,
    next_wrap: Option<&WrapBoundary>,
    sub_line_end_pos_x: Pixels,
) -> Pixels {
    let run = &line.runs[run_index];
    if glyph_index + 1 < run.glyphs.len() {
        if next_wrap.is_some_and(|w| w.run_ix == run_index && w.glyph_ix == glyph_index + 1) {
            return sub_line_end_pos_x;
        }
        return run.glyphs[glyph_index + 1].position.x;
    }
    for (next_run_ix, next_run) in line.runs.iter().enumerate().skip(run_index + 1) {
        if next_run.glyphs.is_empty() {
            continue;
        }
        if next_wrap.is_some_and(|w| w.run_ix == next_run_ix && w.glyph_ix == 0) {
            return sub_line_end_pos_x;
        }
        return next_run.glyphs[0].position.x;
    }
    sub_line_end_pos_x
}

fn shimmer_aligned_origin_x(
    origin: Point<Pixels>,
    align_width: Pixels,
    previous_glyph_x: Pixels,
    align: TextAlign,
    layout: &LineLayout,
    next_wrap: Option<&WrapBoundary>,
) -> Pixels {
    let line_end = next_wrap
        .map(|wrap| layout.runs[wrap.run_ix].glyphs[wrap.glyph_ix].position.x)
        .unwrap_or(layout.width);
    let line_width = line_end - previous_glyph_x;

    match align {
        TextAlign::Left => origin.x,
        TextAlign::Center => (origin.x * 2. + align_width - line_width) / 2.,
        TextAlign::Right => origin.x + align_width - line_width,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext as _, Context, Render, TestAppContext};
    use std::cell::Cell;
    use std::rc::Rc;

    #[test]
    fn shimmer_sweep_is_capped_at_the_animation_budget() {
        for once in [false, true] {
            let animation = loading_animation(Duration::from_millis(1_600), once);
            assert_eq!(
                animation.max_fps,
                Some(SHIMMER_MAX_FPS),
                "every shimmer path must share the app's repeating-animation budget"
            );
        }
    }

    #[test]
    fn shimmer_wave_is_continuous_and_clears_both_edges_without_wrap_seam() {
        assert_eq!(shimmer_wave_intensity(0.0), 1.0);
        assert_eq!(shimmer_wave_intensity(1.0), 0.0);
        assert_eq!(shimmer_wave_intensity(-1.0), 0.0);
        assert!(shimmer_wave_intensity(0.25) > shimmer_wave_intensity(0.5));
        assert!(shimmer_wave_intensity(0.5) > shimmer_wave_intensity(0.75));
        assert!(shimmer_wave_intensity(0.75) > 0.0);

        // Endpoints of the active sweep leave every position in [0.0, 1.0] dark,
        // and the trailing rest window returns None so wrap-around has zero cut.
        let start = shimmer_active_progress(0.0).expect("sweep opens active");
        let near_end =
            shimmer_active_progress(SHIMMER_ACTIVE_FRACTION - 1e-4).expect("still active");
        assert!(shimmer_active_progress(SHIMMER_ACTIVE_FRACTION).is_none());
        assert!(shimmer_active_progress(0.99).is_none());

        for width in [32.0_f32, 120.0, 420.0] {
            let (half_u, start_center) =
                shimmer_line_wave(width, ShimmerSpread::Relative(0.42), 1.0, false, start);
            let (_, end_center) =
                shimmer_line_wave(width, ShimmerSpread::Relative(0.42), 1.0, false, near_end);
            assert_eq!(
                shimmer_wave_intensity((0.0 - start_center) / half_u),
                0.0,
                "left edge must start completely dark at width={width}"
            );
            assert_eq!(
                shimmer_wave_intensity((1.0 - end_center) / half_u),
                0.0,
                "right edge must clear completely before rest beat at width={width}"
            );
        }

        // Coordinated segments share the exact same wave center and half-width
        // so light flows unbroken from an action verb into its target label.
        let (action_half, action_center) =
            shimmer_line_wave(48.0, ShimmerSpread::Relative(0.42), 0.25, true, 0.30);
        let (target_half, target_center) =
            shimmer_line_wave(220.0, ShimmerSpread::Relative(0.42), 0.70, true, 0.30);
        assert_eq!(action_half, target_half);
        assert_eq!(action_center, target_center);
    }

    #[test]
    fn shimmer_glyph_color_interpolates_from_base_to_peak_in_oklab() {
        let base = Hsla {
            h: 0.0,
            s: 0.0,
            l: 0.45,
            a: 1.0,
        };
        let peak = Hsla {
            h: 0.0,
            s: 0.0,
            l: 0.95,
            a: 1.0,
        };
        assert_eq!(shimmer_glyph_color(base, peak, 0.0), base);
        assert_eq!(shimmer_glyph_color(base, peak, 1.0), peak);
        let mid = shimmer_glyph_color(base, peak, 0.5);
        assert!(mid.l > base.l && mid.l < peak.l);

        // Dark muted text brightens toward foreground; light muted text deepens
        // toward foreground ink rather than washing out into white.
        let dark_bg = Hsla {
            h: 0.0,
            s: 0.0,
            l: 0.08,
            a: 1.0,
        };
        let dark_fg = Hsla {
            h: 0.0,
            s: 0.0,
            l: 0.96,
            a: 1.0,
        };
        let dark_peak = shimmer_peak_color(base, dark_bg, dark_fg, true, None);
        assert!(dark_peak.l > base.l + 0.3);

        let light_bg = Hsla {
            h: 0.0,
            s: 0.0,
            l: 0.98,
            a: 1.0,
        };
        let light_fg = Hsla {
            h: 0.0,
            s: 0.0,
            l: 0.12,
            a: 1.0,
        };
        let light_peak = shimmer_peak_color(base, light_bg, light_fg, false, None);
        assert!(light_peak.l < base.l - 0.2);
    }

    #[gpui::test]
    fn shimmer_text_keeps_non_zero_bounds_inside_a_cached_parent(cx: &mut TestAppContext) {
        struct CachedRow {
            renders: Rc<Cell<usize>>,
        }
        impl Render for CachedRow {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                self.renders.set(self.renders.get() + 1);
                div().size_full().child(
                    ShimmerText::new("Thinking…")
                        .id("shimmer-cached-test")
                        .debug_selector("shimmer-cached-test"),
                )
            }
        }

        struct Shell {
            row: gpui::Entity<CachedRow>,
        }
        impl Render for Shell {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().size_full().child(
                    self.row
                        .clone()
                        .cached(StyleRefinement::default().size_full()),
                )
            }
        }

        cx.update(gpui_component::init);
        let row_renders = Rc::new(Cell::new(0));
        let row = cx.new({
            let row_renders = row_renders.clone();
            move |_| CachedRow {
                renders: row_renders,
            }
        });
        let (_, cx) = cx.add_window_view(move |_, _| Shell { row });
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });

        let bounds = cx
            .debug_bounds("shimmer-cached-test")
            .expect("shimmer overlay should be mounted with its debug selector");
        assert!(
            bounds.size.width > px(0.0) && bounds.size.height > px(0.0),
            "shimmer overlay must inherit non-zero intrinsic text bounds, got {:?}",
            bounds.size
        );
    }
}
