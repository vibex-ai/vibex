//! Parameterized vector and transform-driven hover micro-interaction icons.
//!
//! Desktop icon buttons opt into smooth, interruptible hover animations driven
//! by [`crate::motion::HoverFades`] (`motion::icon_hover_t`):
//!
//! - **Vector path morphing** (`canvas` + `PathBuilder` + `window.paint_path`)
//!   renders crisp, DPI-independent strokes and fills that smoothly interpolate
//!   points, angles, trim paths, and multi-part geometry without polluting
//!   GPUI's SVG sprite atlas.
//! - **Static SVG transforms** (`Icon::transform`) handle intricate rigid
//!   silhouettes (`Settings` gear, `Paperclip` coil, `RotateCcw` arrow) via
//!   zero-cost GPU matrix transforms on the cached monochrome sprite.
//!
//! At rest (`progress == 0.0`) or under `cx.reduce_motion()`, every icon keeps
//! its exact original resting silhouette and stroke weight with zero extra
//! container chrome.

use std::cell::{Cell, RefCell};
use std::f32::consts::{FRAC_PI_2, FRAC_PI_3, FRAC_PI_4, PI, TAU};
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, ElementId, Entity, EntityId, FillOptions,
    FillRule, Hsla, InteractiveElement as _, IntoElement, LineCap, LineJoin, ParentElement as _,
    PathBuilder, PathStyle, Pixels, Point, Render, RenderOnce, SharedString,
    StatefulInteractiveElement as _, StrokeOptions, StyleRefinement, Styled as _, Transformation,
    Window, canvas, div, point, px, radians, size,
};
use gpui_component::{Icon, IconName};

use crate::motion;

/// Cubic Bézier handle factor approximating a quarter-circle arc (`4/3 * tan(π/8)`).
const CIRCLE_KAPPA: f32 = 0.552_284_8;

/// Catalog of workbench icons supporting smooth hover micro-interactions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnimatedIconKind {
    /// `+` new-session / add-project icon: 90° spring rotation with subtle pulse.
    Plus,
    /// `message-square.svg`: gentle bubble tilt with message lines drawing in.
    MessageSquare,
    /// `message-lines-fill.svg`: solid speech bubble tilting gently while its
    /// interior message line cutouts expand smoothly.
    MessageLinesFill,
    /// `bot-circle-fill.svg`: exact solid circle with tilted pill eye cutouts
    /// that blink and glance on hover.
    BotCircleFill,
    /// `extensions.svg`: 16×16 3-block L-frame with top-right 45° tile lifting
    /// and tilting outward.
    Extensions,
    /// `speedometer.svg`: gauge arc with teardrop needle sweeping toward peak.
    Speedometer,
    /// `git-branch.svg`: branch junction gliding smoothly up the trunk as the
    /// upper commit node blooms an active center dot.
    GitBranch,
    /// `workflow.svg`: two-stage node cascade with conduit signal flow.
    Workflow,
    /// `settings.svg`: static SVG sprite smoothly rotating one tooth pitch (60°).
    Settings,
    /// `search.svg`: magnifying glass nudging up-left as the lens subtly opens.
    Search,
    /// `folder.svg`: front cover morphing smoothly toward an open folder flap.
    Folder,
    /// `maximize.svg`: four rounded corners gliding outward along diagonals.
    Maximize,
    /// `minimize.svg`: four rounded corners pinching inward along diagonals.
    Minimize,
    /// `close.svg`: crossing strokes turning cleanly with a subtle pinch.
    Close,
    /// `paperclip.svg`: static SVG sprite with a gentle tilted swing.
    Paperclip,
    /// `wand-sparkles.svg`: waving diagonal wand with independently twinkling
    /// plus sparkles.
    WandSparkles,
    /// `audio-lines.svg`: six vertical bars rippling with a travelling wave.
    AudioLines,
    /// `archive.svg`: lid tilting open with a peeking draft sheet inside.
    Archive,
    /// `clock.svg`: full 360° minute sweep and 60° hour advance.
    Clock,
    /// `square-terminal.svg`: steady frame with prompt and cursor dropping
    /// cleanly to the next line as a command line types above.
    SquareTerminal,
    /// `arrow-left.svg`: arrow gliding left with subtle shaft stretch.
    ArrowLeft,
    /// `arrow-right.svg`: arrow gliding right with subtle shaft stretch.
    ArrowRight,
    /// `arrow-down.svg`: arrow gliding downward with subtle shaft stretch.
    ArrowDown,
    /// `rotate-ccw.svg`: static SVG sprite turning 180° counter-clockwise.
    RotateCcw,
    /// `bot.svg`: antenna wiggle, gentle bob, and eye blink.
    Bot,
    /// `monitor.svg`: subtle screen lift with an active display line sweeping in.
    Monitor,
    /// `smartphone.svg`: playful ring wiggle with pulsing home dot.
    Smartphone,
    /// `ellipsis.svg`: three dots performing a staggered vertical wave bounce.
    Ellipsis,
    /// `funnel.svg`: funnel tilting with a filtered droplet emerging from the spout.
    Funnel,
    /// `chevrons-left-right.svg`: inward-pointing chevrons pinching cleanly together.
    ChevronsLeftRight,
    /// `chevrons-right-left.svg`: outward-pointing chevrons spreading cleanly apart.
    ChevronsRightLeft,
    /// `crosshair.svg`: 16×16 reticle turning 45° and locking inward onto a bullseye dot.
    Crosshair,
    /// `layers.svg`: stacked instance layers fanning smoothly apart as the top layer lifts.
    Layers,
    /// `columns-2.svg`: steady frame with center pane divider gliding cleanly right.
    Columns2,
    /// `globe.svg`: steady globe rim and equator with meridian sweeping smoothly across.
    Globe,
    /// `file.svg`: subtle page lift with text lines drawing in on hover.
    File,
    /// `folder-open.svg`: open folder whose front flap tilts smoothly wider on hover.
    FolderOpen,
    /// `file-plus.svg`: steady document silhouette whose centered `+` turns 90°.
    FilePlus,
    /// `folder-plus.svg`: folder silhouette whose centered `+` turns 90°.
    FolderPlus,
    /// `chevrons-right.svg`: twin right-pointing chevrons gliding smoothly rightward.
    ChevronsRight,
}

/// Payload shared between parent draw and [`HoverIconHost`] via element state
/// so parent rebuilds refresh icon parameters without touching the child entity
/// through `cx` (preserving `gpui-fast`'s `splice_cached`).
#[derive(Clone, PartialEq)]
struct HoverIconSpec {
    kind: AnimatedIconKind,
    key: SharedString,
    size: Pixels,
    color: Hsla,
}

/// Isolated fixed-size `.cached()` view hosting one hover-animated icon.
///
/// Driving [`motion::icon_hover_t`] and [`motion::schedule_icon_hover_frame`]
/// inside this leaf entity ensures hovering a pure-icon button splices only
/// this square icon box rather than rebuilding the sidebar, title bar, or
/// workbench.
struct HoverIconHost {
    spec: Rc<RefCell<HoverIconSpec>>,
    dirty_spec: Rc<Cell<bool>>,
}

impl Render for HoverIconHost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.dirty_spec.set(false);
        let spec = self.spec.borrow().clone();
        let progress = motion::icon_hover_t(spec.key.as_ref());
        motion::schedule_icon_hover_frame(
            window.window_handle().window_id(),
            spec.key.as_ref(),
            cx.entity_id(),
            window,
        );
        AnimatedIcon::new(spec.kind, progress)
            .size(spec.size)
            .text_color(spec.color)
    }
}

/// Interactive hover-morphed icon element (`RenderOnce`).
#[derive(Clone, IntoElement)]
pub struct AnimatedIcon {
    kind: AnimatedIconKind,
    progress: f32,
    size: Pixels,
    color: Option<Hsla>,
    hover_key: Option<SharedString>,
}

impl AnimatedIcon {
    /// Creates an animated icon sampled at linear hover `progress` (`0.0..=1.0`).
    pub fn new(kind: AnimatedIconKind, progress: f32) -> Self {
        Self {
            kind,
            progress: progress.clamp(0.0, 1.0),
            size: px(16.0),
            color: None,
            hover_key: None,
        }
    }

    /// Creates an animated icon driven by `motion::icon_hover_t(key)` inside an
    /// isolated fixed-size `.cached()` [`HoverIconHost`] entity.
    pub fn for_hover_key(kind: AnimatedIconKind, key: &str) -> Self {
        Self {
            kind,
            progress: 0.0,
            size: px(16.0),
            color: None,
            hover_key: Some(SharedString::from(key.to_owned())),
        }
    }

    /// Sets the icon's square logical size.
    pub fn size(mut self, size: Pixels) -> Self {
        self.size = size;
        self
    }

    /// Overrides the icon ink color (defaults to inheriting `window.text_style().color`).
    pub fn text_color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }
}

impl RenderOnce for AnimatedIcon {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        if let Some(hover_key) = self.hover_key {
            let resolved_color = self.color.unwrap_or_else(|| window.text_style().color);
            let next_spec = HoverIconSpec {
                kind: self.kind,
                key: hover_key.clone(),
                size: self.size,
                color: resolved_color,
            };
            let host_id = ElementId::Name(SharedString::from(format!("hover-icon:{hover_key}")));
            let ((entity, dirty_spec), spec_changed) =
                window.with_global_id(host_id, |global_id, window| {
                    window.with_element_state::<(
                        Entity<HoverIconHost>,
                        Rc<RefCell<HoverIconSpec>>,
                        Rc<Cell<bool>>,
                    ), _>(global_id, |state, _| match state {
                        Some((entity, spec, dirty_spec)) => {
                            let mut current = spec.borrow_mut();
                            let changed = *current != next_spec;
                            if changed {
                                *current = next_spec;
                                dirty_spec.set(true);
                            }
                            drop(current);
                            (
                                ((entity.clone(), dirty_spec.clone()), changed),
                                (entity, spec, dirty_spec),
                            )
                        }
                        None => {
                            let spec = Rc::new(RefCell::new(next_spec));
                            let dirty_spec = Rc::new(Cell::new(false));
                            let entity = cx.new({
                                let spec = spec.clone();
                                let dirty_spec = dirty_spec.clone();
                                move |_| HoverIconHost { spec, dirty_spec }
                            });
                            (
                                ((entity.clone(), dirty_spec.clone()), false),
                                (entity, spec, dirty_spec),
                            )
                        }
                    })
                });
            let entity_id = entity.entity_id();
            if spec_changed {
                window.on_next_frame(move |_, cx| {
                    if dirty_spec.get() {
                        cx.notify(entity_id);
                    }
                });
            }
            motion::register_hover_icon_host(
                window.window_handle().window_id(),
                hover_key.as_ref(),
                entity_id,
            );
            return entity
                .cached(StyleRefinement::default().flex_none().size(self.size))
                .into_any_element();
        }

        let t = if cx.reduce_motion() {
            0.0
        } else {
            self.progress.clamp(0.0, 1.0)
        };

        // Static-SVG transform path for intricate rigid silhouettes so the
        // sprite stays 100% pixel-identical to the source asset with zero
        // re-rasterization.
        match self.kind {
            AnimatedIconKind::Settings => {
                let angle = motion::EASE_OUT_EXPO.eval(t) * FRAC_PI_3;
                let mut icon = Icon::new(IconName::Settings)
                    .size(self.size)
                    .transform(Transformation::rotate(radians(angle)));
                if let Some(color) = self.color {
                    icon = icon.text_color(color);
                }
                return icon.into_any_element();
            }
            AnimatedIconKind::Paperclip => {
                let smooth = motion::EASE_IN_OUT.eval(t);
                let wave = (t * PI).sin();
                let angle = (-12.0_f32 * smooth + 6.0 * wave).to_radians();
                let sc = 1.0 + 0.04 * smooth;
                let mut icon = Icon::default()
                    .path("icons/vibex/paperclip.svg")
                    .size(self.size)
                    .transform(Transformation::rotate(radians(angle)).with_scaling(size(sc, sc)));
                if let Some(color) = self.color {
                    icon = icon.text_color(color);
                }
                return icon.into_any_element();
            }
            AnimatedIconKind::RotateCcw => {
                let angle = -motion::EASE_OUT_EXPO.eval(t) * PI;
                let mut icon = Icon::default()
                    .path("icons/vibex/rotate-ccw.svg")
                    .size(self.size)
                    .transform(Transformation::rotate(radians(angle)));
                if let Some(color) = self.color {
                    icon = icon.text_color(color);
                }
                return icon.into_any_element();
            }
            _ => {}
        }

        let kind = self.kind;
        let color_override = self.color;
        canvas(
            |_, _, _| (),
            move |bounds, (), window, _cx| {
                let color = color_override.unwrap_or_else(|| window.text_style().color);
                paint_vector_icon(kind, t, bounds, color, window);
            },
        )
        .flex_none()
        .size(self.size)
        .into_any_element()
    }
}

/// Wraps an icon button with a transparent hover hitbox driving `key` in
/// [`crate::motion::HoverFades`] without adding any frame or visual chrome.
///
/// Necessary whenever the child button carries a `.tooltip(...)`, because the
/// kit's tooltip occupies the button's single `on_hover` slot.
pub fn hover_icon_wrapper<E>(key: impl Into<SharedString>, owner: EntityId, child: E) -> AnyElement
where
    E: IntoElement,
{
    let key = key.into();
    let id = SharedString::from(format!("{key}:hover"));
    div()
        .id(id)
        .flex_none()
        .on_hover(motion::hover_listener(owner, key))
        .child(child)
        .into_any_element()
}

// ---------------------------------------------------------------------------
// 2D viewBox geometry helpers
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct Vb {
    ox: f32,
    oy: f32,
    scale: f32,
}

impl Vb {
    fn new(bounds: Bounds<Pixels>, viewbox_size: f32) -> Option<Self> {
        let w = f32::from(bounds.size.width);
        let h = f32::from(bounds.size.height);
        let span = w.min(h);
        if span <= 1.0 || viewbox_size <= 0.0 {
            return None;
        }
        Some(Self {
            ox: f32::from(bounds.origin.x) + (w - span) * 0.5,
            oy: f32::from(bounds.origin.y) + (h - span) * 0.5,
            scale: span / viewbox_size,
        })
    }

    fn pt(&self, x: f32, y: f32) -> Point<Pixels> {
        point(px(self.ox + x * self.scale), px(self.oy + y * self.scale))
    }

    fn p(&self, v: [f32; 2]) -> Point<Pixels> {
        self.pt(v[0], v[1])
    }

    fn stroke(&self, width_vb: f32) -> PathBuilder {
        let width = (width_vb * self.scale).max(0.75);
        PathBuilder::stroke(px(width)).with_style(PathStyle::Stroke(StrokeOptions {
            line_width: width,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Default::default()
        }))
    }

    fn fill(&self, fill_rule: FillRule) -> PathBuilder {
        PathBuilder::fill().with_style(PathStyle::Fill(FillOptions { fill_rule }))
    }
}

#[inline]
fn rot_around(p: [f32; 2], c: [f32; 2], angle: f32) -> [f32; 2] {
    if angle.abs() < 1e-6 {
        return p;
    }
    let (s, cs) = angle.sin_cos();
    let dx = p[0] - c[0];
    let dy = p[1] - c[1];
    [c[0] + dx * cs - dy * s, c[1] + dx * s + dy * cs]
}

#[inline]
fn scale_around(p: [f32; 2], c: [f32; 2], scale: f32) -> [f32; 2] {
    [c[0] + (p[0] - c[0]) * scale, c[1] + (p[1] - c[1]) * scale]
}

#[inline]
fn xform(p: [f32; 2], c: [f32; 2], angle: f32, scale: f32, shift: [f32; 2]) -> [f32; 2] {
    let r = rot_around(scale_around(p, c, scale), c, angle);
    [r[0] + shift[0], r[1] + shift[1]]
}

fn add_circle_contour(pb: &mut PathBuilder, vb: Vb, cx: f32, cy: f32, r: f32) {
    let k = r * CIRCLE_KAPPA;
    pb.move_to(vb.pt(cx + r, cy));
    pb.cubic_bezier_to(
        vb.pt(cx, cy + r),
        vb.pt(cx + r, cy + k),
        vb.pt(cx + k, cy + r),
    );
    pb.cubic_bezier_to(
        vb.pt(cx - r, cy),
        vb.pt(cx - k, cy + r),
        vb.pt(cx - r, cy + k),
    );
    pb.cubic_bezier_to(
        vb.pt(cx, cy - r),
        vb.pt(cx - r, cy - k),
        vb.pt(cx - k, cy - r),
    );
    pb.cubic_bezier_to(
        vb.pt(cx + r, cy),
        vb.pt(cx + k, cy - r),
        vb.pt(cx + r, cy - k),
    );
    pb.close();
}

/// Adds a closed rounded rectangle centered at `center` with dimensions
/// `dims` (`[w, h]`), corner radius `r`, and rotation `angle` (radians).
fn add_rotated_rounded_rect(
    pb: &mut PathBuilder,
    vb: Vb,
    center: [f32; 2],
    dims: [f32; 2],
    r: f32,
    angle: f32,
) {
    let [cx, cy] = center;
    let hw = dims[0] * 0.5;
    let hh = dims[1] * 0.5;
    let r = r.min(hw).min(hh).max(0.0);
    let k = r * CIRCLE_KAPPA;
    let map = |lx: f32, ly: f32| vb.p(rot_around([cx + lx, cy + ly], [cx, cy], angle));

    pb.move_to(map(-hw + r, -hh));
    pb.line_to(map(hw - r, -hh));
    if r > 1e-4 {
        pb.cubic_bezier_to(map(hw, -hh + r), map(hw - r + k, -hh), map(hw, -hh + r - k));
    }
    pb.line_to(map(hw, hh - r));
    if r > 1e-4 {
        pb.cubic_bezier_to(map(hw - r, hh), map(hw, hh - r + k), map(hw - r + k, hh));
    }
    pb.line_to(map(-hw + r, hh));
    if r > 1e-4 {
        pb.cubic_bezier_to(map(-hw, hh - r), map(-hw + r - k, hh), map(-hw, hh - r + k));
    }
    pb.line_to(map(-hw, -hh + r));
    if r > 1e-4 {
        pb.cubic_bezier_to(
            map(-hw + r, -hh),
            map(-hw, -hh + r - k),
            map(-hw + r - k, -hh),
        );
    }
    pb.close();
}

/// Adds a tilted pill/capsule contour centered at `center`, oriented along
/// `tilt` (radians from vertical +Y axis), with straight half-segment `half_len`,
/// width radius `rx`, and end-cap radius `ry`.
fn add_tilted_capsule(
    pb: &mut PathBuilder,
    vb: Vb,
    center: [f32; 2],
    tilt: f32,
    half_len: f32,
    rx: f32,
    ry: f32,
) {
    // Local coordinates: +u perpendicular right, +v along capsule axis downward.
    // Axis unit vector for tilt angle θ: (-sin θ, cos θ); perp right: (cos θ, sin θ).
    let (s, c) = tilt.sin_cos();
    let map = |u: f32, v: f32| {
        let x = center[0] + u * c - v * s;
        let y = center[1] + u * s + v * c;
        vb.pt(x, y)
    };
    let kx = rx * CIRCLE_KAPPA;
    let ky = ry * CIRCLE_KAPPA;

    pb.move_to(map(-rx, -half_len));
    if half_len > 1e-4 {
        pb.line_to(map(-rx, half_len));
    }
    pb.cubic_bezier_to(
        map(0.0, half_len + ry),
        map(-rx, half_len + ky),
        map(-kx, half_len + ry),
    );
    pb.cubic_bezier_to(
        map(rx, half_len),
        map(kx, half_len + ry),
        map(rx, half_len + ky),
    );
    if half_len > 1e-4 {
        pb.line_to(map(rx, -half_len));
    }
    pb.cubic_bezier_to(
        map(0.0, -half_len - ry),
        map(rx, -half_len - ky),
        map(kx, -half_len - ry),
    );
    pb.cubic_bezier_to(
        map(-rx, -half_len),
        map(-kx, -half_len - ry),
        map(-rx, -half_len - ky),
    );
    pb.close();
}

/// Adds a circular arc centered at `center` with radius `r` from `start_rad`
/// to `end_rad` (positive delta sweeps clockwise in screen coordinates).
fn add_arc(
    pb: &mut PathBuilder,
    vb: Vb,
    center: [f32; 2],
    r: f32,
    start_rad: f32,
    end_rad: f32,
    move_start: bool,
) {
    let [cx, cy] = center;
    let total = end_rad - start_rad;
    let steps = ((total.abs() / FRAC_PI_2).ceil() as usize).max(1);
    let step = total / steps as f32;
    if move_start {
        pb.move_to(vb.pt(cx + r * start_rad.cos(), cy + r * start_rad.sin()));
    }
    for i in 0..steps {
        let a0 = start_rad + i as f32 * step;
        let a1 = a0 + step;
        let alpha = (4.0 / 3.0) * (step * 0.25).tan();
        let (s0, c0) = a0.sin_cos();
        let (s1, c1) = a1.sin_cos();
        let p0 = [cx + r * c0, cy + r * s0];
        let p1 = [cx + r * c1, cy + r * s1];
        let ctrl1 = [p0[0] - alpha * r * s0, p0[1] + alpha * r * c0];
        let ctrl2 = [p1[0] + alpha * r * s1, p1[1] - alpha * r * c1];
        pb.cubic_bezier_to(vb.p(p1), vb.p(ctrl1), vb.p(ctrl2));
    }
}

fn paint_builder(pb: PathBuilder, color: Hsla, window: &mut Window) {
    if let Ok(path) = pb.build() {
        window.paint_path(path, color);
    }
}

// ---------------------------------------------------------------------------
// Per-icon vector painters (each matching its source SVG at t = 0.0)
// ---------------------------------------------------------------------------

fn paint_vector_icon(
    kind: AnimatedIconKind,
    t: f32,
    bounds: Bounds<Pixels>,
    color: Hsla,
    window: &mut Window,
) {
    match kind {
        AnimatedIconKind::Plus => paint_plus(t, bounds, color, window),
        AnimatedIconKind::MessageSquare => paint_message_square(t, bounds, color, window),
        AnimatedIconKind::MessageLinesFill => paint_message_lines_fill(t, bounds, color, window),
        AnimatedIconKind::BotCircleFill => paint_bot_circle_fill(t, bounds, color, window),
        AnimatedIconKind::Extensions => paint_extensions(t, bounds, color, window),
        AnimatedIconKind::Speedometer => paint_speedometer(t, bounds, color, window),
        AnimatedIconKind::GitBranch => paint_git_branch(t, bounds, color, window),
        AnimatedIconKind::Workflow => paint_workflow(t, bounds, color, window),
        AnimatedIconKind::Search => paint_search(t, bounds, color, window),
        AnimatedIconKind::Folder => paint_folder(t, bounds, color, window),
        AnimatedIconKind::Maximize => paint_maximize(t, bounds, color, window),
        AnimatedIconKind::Minimize => paint_minimize(t, bounds, color, window),
        AnimatedIconKind::Close => paint_close(t, bounds, color, window),
        AnimatedIconKind::WandSparkles => paint_wand_sparkles(t, bounds, color, window),
        AnimatedIconKind::AudioLines => paint_audio_lines(t, bounds, color, window),
        AnimatedIconKind::Archive => paint_archive(t, bounds, color, window),
        AnimatedIconKind::Clock => paint_clock(t, bounds, color, window),
        AnimatedIconKind::SquareTerminal => paint_square_terminal(t, bounds, color, window),
        AnimatedIconKind::ArrowLeft => paint_arrow_horizontal(t, -1.0, bounds, color, window),
        AnimatedIconKind::ArrowRight => paint_arrow_horizontal(t, 1.0, bounds, color, window),
        AnimatedIconKind::ArrowDown => paint_arrow_down(t, bounds, color, window),
        AnimatedIconKind::Bot => paint_bot(t, bounds, color, window),
        AnimatedIconKind::Monitor => paint_monitor(t, bounds, color, window),
        AnimatedIconKind::Smartphone => paint_smartphone(t, bounds, color, window),
        AnimatedIconKind::Ellipsis => paint_ellipsis(t, bounds, color, window),
        AnimatedIconKind::Funnel => paint_funnel(t, bounds, color, window),
        AnimatedIconKind::ChevronsLeftRight => paint_chevrons_pair(t, true, bounds, color, window),
        AnimatedIconKind::ChevronsRightLeft => paint_chevrons_pair(t, false, bounds, color, window),
        AnimatedIconKind::Crosshair => paint_crosshair(t, bounds, color, window),
        AnimatedIconKind::Layers => paint_layers(t, bounds, color, window),
        AnimatedIconKind::Columns2 => paint_columns_2(t, bounds, color, window),
        AnimatedIconKind::Globe => paint_globe(t, bounds, color, window),
        AnimatedIconKind::File => paint_file(t, bounds, color, window),
        AnimatedIconKind::FolderOpen => paint_folder_open(t, bounds, color, window),
        AnimatedIconKind::FilePlus => paint_file_plus(t, bounds, color, window),
        AnimatedIconKind::FolderPlus => paint_folder_plus(t, bounds, color, window),
        AnimatedIconKind::ChevronsRight => paint_chevrons_right(t, bounds, color, window),
        AnimatedIconKind::Settings | AnimatedIconKind::Paperclip | AnimatedIconKind::RotateCcw => {}
    }
}

fn paint_plus(t: f32, bounds: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let Some(vb) = Vb::new(bounds, 24.0) else {
        return;
    };
    let angle = motion::ease_out_back(t) * FRAC_PI_2;
    let sc = 1.0 + (t * PI).sin() * 0.06;
    let c = [12.0, 12.0];
    let mut pb = vb.stroke(2.0);
    pb.move_to(vb.p(xform([5.0, 12.0], c, angle, sc, [0.0, 0.0])));
    pb.line_to(vb.p(xform([19.0, 12.0], c, angle, sc, [0.0, 0.0])));
    pb.move_to(vb.p(xform([12.0, 5.0], c, angle, sc, [0.0, 0.0])));
    pb.line_to(vb.p(xform([12.0, 19.0], c, angle, sc, [0.0, 0.0])));
    paint_builder(pb, color, window);
}

fn paint_message_square(t: f32, bounds: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let Some(vb) = Vb::new(bounds, 24.0) else {
        return;
    };
    let wave = (t * PI).sin();
    let angle = (-5.5_f32 * wave).to_radians();
    let shift = [0.0, -0.65 * wave];
    let c = [12.0, 12.0];
    let m = |p: [f32; 2]| vb.p(xform(p, c, angle, 1.0, shift));

    // Exact path from `icons/vibex/message-square.svg`:
    // M21 15 a4 4 0 0 1-4 4 H8 l-5 3 V7 a4 4 0 0 1 4-4 h10 a4 4 0 0 1 4 4 z
    let k = 4.0 * CIRCLE_KAPPA;
    let mut pb = vb.stroke(2.0);
    pb.move_to(m([21.0, 15.0]));
    pb.cubic_bezier_to(m([17.0, 19.0]), m([21.0, 15.0 + k]), m([17.0 + k, 19.0]));
    pb.line_to(m([8.0, 19.0]));
    pb.line_to(m([3.0, 22.0]));
    pb.line_to(m([3.0, 7.0]));
    pb.cubic_bezier_to(m([7.0, 3.0]), m([3.0, 7.0 - k]), m([7.0 - k, 3.0]));
    pb.line_to(m([17.0, 3.0]));
    pb.cubic_bezier_to(m([21.0, 7.0]), m([17.0 + k, 3.0]), m([21.0, 7.0 - k]));
    pb.close();
    paint_builder(pb, color, window);

    // On hover, two subtle message lines draw inside the bubble; at rest t == 0
    // nothing extra is drawn so the silhouette matches the static SVG exactly.
    if t > 0.03 {
        let l1 = motion::EASE_OUT_EXPO.eval((t * 1.45).clamp(0.0, 1.0));
        let l2 = motion::EASE_OUT_EXPO.eval(((t - 0.16) * 1.45).clamp(0.0, 1.0));
        let alpha = (t * 2.2).clamp(0.0, 1.0);
        let mut lines = vb.stroke(1.8);
        if l1 > 0.02 {
            lines.move_to(m([7.8, 9.2]));
            lines.line_to(m([7.8 + 7.6 * l1, 9.2]));
        }
        if l2 > 0.02 {
            lines.move_to(m([7.8, 13.0]));
            lines.line_to(m([7.8 + 5.0 * l2, 13.0]));
        }
        paint_builder(lines, color.opacity(alpha), window);
    }
}

fn paint_message_lines_fill(t: f32, bounds: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let Some(vb) = Vb::new(bounds, 24.0) else {
        return;
    };
    let smooth = motion::EASE_IN_OUT.eval(t);
    let expo = motion::EASE_OUT_EXPO.eval(t);
    let wave = (t * PI).sin();

    // Exact geometry from `icons/vibex/message-lines-fill.svg`:
    // Solid speech bubble with bottom-left tail and two horizontal pill
    // cutouts: top `(8..16, 9, r=1)` and bottom `(8..13, 13, r=1)`.
    let pivot = [12.0, 11.0];
    let angle = (-7.5_f32 * wave).to_radians();
    let shift = [0.0, -0.65 * wave];
    let m = |p: [f32; 2]| vb.p(xform(p, pivot, angle, 1.0, shift));

    let mut pb = vb.fill(FillRule::EvenOdd);
    pb.move_to(m([12.0, 2.0]));
    pb.cubic_bezier_to(m([23.0, 11.0]), m([17.8553, 2.0]), m([23.0, 5.8327]));
    pb.cubic_bezier_to(m([12.0, 20.0]), m([23.0, 16.1673]), m([17.8553, 20.0]));
    pb.cubic_bezier_to(
        m([9.7236, 19.8047]),
        m([11.2351, 20.0]),
        m([10.4723, 19.9337]),
    );
    pb.line_to(m([5.4385, 21.8984]));
    pb.cubic_bezier_to(
        m([4.5098, 21.8721]),
        m([5.1434, 22.0425]),
        m([4.7961, 22.0329]),
    );
    pb.cubic_bezier_to(
        m([4.0039, 21.0928]),
        m([4.2235, 21.7112]),
        m([4.0344, 21.4197]),
    );
    pb.line_to(m([3.6084, 16.8252]));
    pb.cubic_bezier_to(m([1.0, 11.0]), m([1.9521, 15.2269]), m([1.0, 13.1718]));
    pb.cubic_bezier_to(m([12.0, 2.0]), m([1.0, 5.8327]), m([6.1447, 2.0]));
    pb.close();

    // Two pill cutouts move with the bubble while the bottom line visibly
    // types outward (13 -> 16.2) and the line spacing opens slightly.
    let top_x0 = 8.0_f32;
    let top_x1 = motion::lerp(16.0, 16.5, smooth);
    let top_y = 9.0 - 0.3 * smooth;
    let top_center = xform([(top_x0 + top_x1) * 0.5, top_y], pivot, angle, 1.0, shift);
    add_tilted_capsule(
        &mut pb,
        vb,
        top_center,
        -FRAC_PI_2 + angle,
        (top_x1 - top_x0) * 0.5,
        1.0,
        1.0,
    );

    let bot_x0 = 8.0_f32;
    let bot_x1 = motion::lerp(13.0, 16.2, expo);
    let bot_y = 13.0 + 0.3 * smooth;
    let bot_center = xform([(bot_x0 + bot_x1) * 0.5, bot_y], pivot, angle, 1.0, shift);
    add_tilted_capsule(
        &mut pb,
        vb,
        bot_center,
        -FRAC_PI_2 + angle,
        (bot_x1 - bot_x0) * 0.5,
        1.0,
        1.0,
    );

    paint_builder(pb, color, window);
}

fn paint_bot_circle_fill(t: f32, bounds: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let Some(vb) = Vb::new(bounds, 24.0) else {
        return;
    };
    let smooth = motion::EASE_IN_OUT.eval(t);
    let hop = -(t * PI).sin() * 0.65;

    // Smooth blink centered at t = 0.50: eye capsule squashes into a crisp blink
    // mid-transition and reopens smoothly.
    let blink_raw = (1.0 - (t - 0.50).abs() / 0.28).clamp(0.0, 1.0);
    let blink = blink_raw * blink_raw * (3.0 - 2.0 * blink_raw);

    // Exact geometry from `icons/vibex/bot-circle-fill.svg`:
    // Outer circle (12, 12, r=11), two tilted capsule cutouts at θ = -8.667°.
    let base_tilt = -0.151_27_f32;
    let tilt = base_tilt + 0.065 * smooth;
    let half_len = motion::lerp(1.5, 0.0, blink);
    let cap_ry = motion::lerp(1.0, 0.32, blink);
    let eye_dx = -0.72 * smooth;
    let eye_dy = 0.38 * smooth;

    let mut pb = vb.fill(FillRule::EvenOdd);
    add_circle_contour(&mut pb, vb, 12.0, 12.0 + hop, 11.0);
    add_tilted_capsule(
        &mut pb,
        vb,
        [12.226 + eye_dx, 9.0856 + hop + eye_dy],
        tilt,
        half_len,
        1.0,
        cap_ry,
    );
    add_tilted_capsule(
        &mut pb,
        vb,
        [16.1803 + eye_dx, 8.4828 + hop + eye_dy],
        tilt,
        half_len,
        1.0,
        cap_ry,
    );
    paint_builder(pb, color, window);
}

fn paint_extensions(t: f32, bounds: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let Some(vb) = Vb::new(bounds, 16.0) else {
        return;
    };
    let spring = motion::ease_out_back(t);

    // Exact 16×16 proportions from `icons/vibex/extensions.svg`:
    // Continuous outer L-perimeter (rounded outer corners, crisp inner elbow)
    // plus the two inner cell dividers, and a 45°-rotated top-right square.
    let r = 0.9_f32;
    let k = r * CIRCLE_KAPPA;
    let (x0, xm, x1) = (1.47_f32, 7.53_f32, 13.60_f32);
    let (y0, ym, y1) = (2.39_f32, 8.46_f32, 14.53_f32);

    let mut grid = vb.stroke(0.94);
    grid.move_to(vb.pt(x0 + r, y0));
    grid.line_to(vb.pt(xm - r, y0));
    grid.cubic_bezier_to(
        vb.pt(xm, y0 + r),
        vb.pt(xm - r + k, y0),
        vb.pt(xm, y0 + r - k),
    );
    grid.line_to(vb.pt(xm, ym));
    grid.line_to(vb.pt(x1 - r, ym));
    grid.cubic_bezier_to(
        vb.pt(x1, ym + r),
        vb.pt(x1 - r + k, ym),
        vb.pt(x1, ym + r - k),
    );
    grid.line_to(vb.pt(x1, y1 - r));
    grid.cubic_bezier_to(
        vb.pt(x1 - r, y1),
        vb.pt(x1, y1 - r + k),
        vb.pt(x1 - r + k, y1),
    );
    grid.line_to(vb.pt(x0 + r, y1));
    grid.cubic_bezier_to(
        vb.pt(x0, y1 - r),
        vb.pt(x0 + r - k, y1),
        vb.pt(x0, y1 - r + k),
    );
    grid.line_to(vb.pt(x0, y0 + r));
    grid.cubic_bezier_to(
        vb.pt(x0 + r, y0),
        vb.pt(x0, y0 + r - k),
        vb.pt(x0 + r - k, y0),
    );
    grid.close();

    grid.move_to(vb.pt(x0, ym));
    grid.line_to(vb.pt(xm, ym));
    grid.move_to(vb.pt(xm, ym));
    grid.line_to(vb.pt(xm, y1));
    paint_builder(grid, color, window);

    // Top-right 45° diamond tile lifts smoothly outward and tilts slightly on hover.
    let lift = 0.58 * spring;
    let rot = FRAC_PI_4 + 0.22 * spring;
    let mut tile = vb.stroke(0.94);
    add_rotated_rounded_rect(
        &mut tile,
        vb,
        [11.033 + lift, 4.957 - lift],
        [4.68, 4.68],
        0.78,
        rot,
    );
    paint_builder(tile, color, window);
}

fn paint_speedometer(t: f32, bounds: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let Some(vb) = Vb::new(bounds, 24.0) else {
        return;
    };
    let spring = motion::ease_out_back(t);

    // Exact gauge arcs from `icons/vibex/speedometer.svg`:
    // Center (12, 13), ring radius 9, stroke 2, open bottom and needle gap at ~2 o'clock.
    let mut arcs = vb.stroke(2.0);
    add_arc(
        &mut arcs,
        vb,
        [12.0, 13.0],
        9.0,
        135.0_f32.to_radians(),
        302.0_f32.to_radians(),
        true,
    );
    add_arc(
        &mut arcs,
        vb,
        [12.0, 13.0],
        9.0,
        332.0_f32.to_radians(),
        405.0_f32.to_radians(),
        true,
    );
    paint_builder(arcs, color, window);

    // Filled teardrop needle centered at (12, 13), resting at -45° (exact SVG
    // pose) and sweeping clockwise toward redline on hover.
    let hub_r = 2.85_f32;
    let tip_len = 11.35_f32;
    let theta = motion::lerp(-FRAC_PI_4, -10.0_f32.to_radians(), spring);
    let tangent_offset = (hub_r / tip_len).acos();
    let start_a = theta + tangent_offset;
    let end_a = theta + TAU - tangent_offset;
    let tip = [12.0 + tip_len * theta.cos(), 13.0 + tip_len * theta.sin()];

    let mut needle = vb.fill(FillRule::NonZero);
    add_arc(&mut needle, vb, [12.0, 13.0], hub_r, start_a, end_a, true);
    needle.line_to(vb.p(tip));
    needle.close();
    paint_builder(needle, color, window);
}

fn paint_git_branch(t: f32, bounds: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let Some(vb) = Vb::new(bounds, 24.0) else {
        return;
    };

    // Exact paths from `icons/git-branch.svg`:
    // Stem x=6 from y=3..15, bottom commit (6, 18, r=3), upper commit (18, 6, r=3),
    // quarter-circle branch arc (6, 15) -> (15, 6).
    //
    // Smooth, non-flashing morph: every stroke remains continuous at full ink
    // opacity while the branch fork glides cleanly up the trunk (`y = 15 -> 9.8`)
    // and the upper commit node lifts slightly and blooms a solid active dot.
    let spring = motion::ease_out_back(t);
    let smooth = motion::EASE_IN_OUT.eval(t);

    let trunk_top_y = motion::lerp(3.0, 2.4, smooth);
    let fork_y = motion::lerp(15.0, 9.8, spring);
    let top_cx = motion::lerp(18.0, 18.6, spring);
    let top_cy = motion::lerp(6.0, 5.4, spring);
    let top_r = motion::lerp(3.0, 3.35, smooth);
    let attach_x = top_cx - top_r;
    let attach_y = top_cy;

    let dx = attach_x - 6.0;
    let dy = fork_y - attach_y;

    let mut pb = vb.stroke(2.0);
    pb.move_to(vb.pt(6.0, trunk_top_y));
    pb.line_to(vb.pt(6.0, 15.0));

    pb.move_to(vb.pt(6.0, fork_y));
    pb.cubic_bezier_to(
        vb.pt(attach_x, attach_y),
        vb.pt(6.0, fork_y - dy * CIRCLE_KAPPA),
        vb.pt(attach_x - dx * CIRCLE_KAPPA, attach_y),
    );

    add_circle_contour(&mut pb, vb, top_cx, top_cy, top_r);
    add_circle_contour(&mut pb, vb, 6.0, 18.0, 3.0);
    paint_builder(pb, color, window);

    if t > 0.05 {
        let dot_t = ((t - 0.05) / 0.95).clamp(0.0, 1.0);
        let dot_r = 1.55 * motion::EASE_OUT_EXPO.eval(dot_t);
        if dot_r > 0.15 {
            let mut dot = vb.fill(FillRule::NonZero);
            add_circle_contour(&mut dot, vb, top_cx, top_cy, dot_r);
            paint_builder(dot, color, window);
        }
    }
}

fn paint_workflow(t: f32, bounds: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let Some(vb) = Vb::new(bounds, 24.0) else {
        return;
    };

    // Exact paths from `icons/vibex/workflow.svg`:
    // rect(3,3,8,8,rx=2), M7 11 v4 a2 2 0 0 0 2 2 h4, rect(13,13,8,8,rx=2).
    //
    // Redesign: unmistakable two-stage execution cascade:
    // 1) Top-left node tilts -18° and pops upward,
    // 2) Bold signal bead sweeps down and across the elbow conduit,
    // 3) Bottom-right node catches the impulse with +18° counter-tilt, pop,
    //    and a solid active dot blooming at its center.
    let t1 = (t / 0.45).clamp(0.0, 1.0);
    let tp = ((t - 0.12) / 0.66).clamp(0.0, 1.0);
    let t2 = ((t - 0.45) / 0.55).clamp(0.0, 1.0);

    let wave1 = (t1 * PI).sin();
    let wave2 = (t2 * PI).sin();
    let rot1 = (-18.0_f32 * wave1).to_radians();
    let sc1 = 1.0 + 0.18 * wave1;
    let cy1 = 7.0 - 0.9 * wave1;

    let rot2 = (18.0_f32 * wave2).to_radians();
    let sc2 = 1.0 + 0.20 * wave2;
    let cx2 = 17.0 + 0.55 * wave2;
    let cy2 = 17.0 + 0.55 * wave2;

    // Elbow conduit dims slightly ahead of the travelling signal during flight.
    let k = 2.0 * CIRCLE_KAPPA;
    let conduit_alpha = if t > 0.02 && t < 0.95 {
        motion::lerp(1.0, 0.42, (tp * PI).sin())
    } else {
        1.0
    };
    let mut elbow = vb.stroke(2.0);
    elbow.move_to(vb.pt(7.0, 11.0));
    elbow.line_to(vb.pt(7.0, 15.0));
    elbow.cubic_bezier_to(vb.pt(9.0, 17.0), vb.pt(7.0, 15.0 + k), vb.pt(9.0 - k, 17.0));
    elbow.line_to(vb.pt(13.0, 17.0));
    paint_builder(elbow, color.opacity(conduit_alpha), window);

    // Highlighted progress segment behind the travelling signal bead.
    if tp > 0.02 && tp < 0.99 {
        let p = motion::EASE_IN_OUT.eval(tp);
        let mut lit = vb.stroke(2.15);
        lit.move_to(vb.pt(7.0, 11.0));
        if p <= 0.5 {
            let s = p * 2.0;
            let by = motion::lerp(11.0, 16.6, s);
            lit.line_to(vb.pt(7.0, by));
            paint_builder(lit, color, window);

            let mut bead = vb.fill(FillRule::NonZero);
            add_circle_contour(&mut bead, vb, 7.0, by, 2.25);
            paint_builder(bead, color.opacity((tp * PI).sin().max(0.25)), window);
        } else {
            let s = (p - 0.5) * 2.0;
            let bx = motion::lerp(7.4, 13.0, s);
            lit.line_to(vb.pt(7.0, 15.0));
            lit.cubic_bezier_to(vb.pt(9.0, 17.0), vb.pt(7.0, 15.0 + k), vb.pt(9.0 - k, 17.0));
            lit.line_to(vb.pt(bx, 17.0));
            paint_builder(lit, color, window);

            let mut bead = vb.fill(FillRule::NonZero);
            add_circle_contour(&mut bead, vb, bx, 17.0, 2.25);
            paint_builder(bead, color.opacity((tp * PI).sin().max(0.25)), window);
        }
    }

    // Two rounded workflow nodes.
    let mut nodes = vb.stroke(2.0);
    add_rotated_rounded_rect(
        &mut nodes,
        vb,
        [7.0, cy1],
        [8.0 * sc1, 8.0 * sc1],
        2.0,
        rot1,
    );
    add_rotated_rounded_rect(
        &mut nodes,
        vb,
        [cx2, cy2],
        [8.0 * sc2, 8.0 * sc2],
        2.0,
        rot2,
    );
    paint_builder(nodes, color, window);

    // Active dot blooming inside the destination node once the signal arrives.
    if t2 > 0.05 {
        let dot_r = 1.85 * motion::ease_out_back(t2).max(0.0);
        if dot_r > 0.15 {
            let mut active = vb.fill(FillRule::NonZero);
            add_circle_contour(&mut active, vb, cx2, cy2, dot_r);
            paint_builder(active, color, window);
        }
    }
}

fn paint_search(t: f32, bounds: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let Some(vb) = Vb::new(bounds, 24.0) else {
        return;
    };
    let smooth = motion::EASE_IN_OUT.eval(t);
    let wave = (t * PI).sin();
    let shift = -0.75 * wave - 0.45 * smooth;
    let cx = 11.0 + shift;
    let cy = 11.0 + shift;
    let r = 8.0 + 0.4 * smooth;

    let handle_start = [cx + r * FRAC_PI_4.cos(), cy + r * FRAC_PI_4.sin()];
    let handle_end = [21.0 + shift * 0.55, 21.0 + shift * 0.55];

    let mut pb = vb.stroke(2.0);
    add_circle_contour(&mut pb, vb, cx, cy, r);
    pb.move_to(vb.p(handle_start));
    pb.line_to(vb.p(handle_end));
    paint_builder(pb, color, window);
}

fn paint_folder(t: f32, bounds: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let Some(vb) = Vb::new(bounds, 24.0) else {
        return;
    };
    let s = motion::EASE_IN_OUT.eval(t);
    let k = 2.0 * CIRCLE_KAPPA;

    let right_x = motion::lerp(22.0, 20.0, s);
    let mut back = vb.stroke(2.0);
    if s < 0.01 {
        back.move_to(vb.pt(20.0, 20.0));
        back.cubic_bezier_to(
            vb.pt(22.0, 18.0),
            vb.pt(20.0 + k, 20.0),
            vb.pt(22.0, 18.0 + k),
        );
        back.line_to(vb.pt(22.0, 8.0));
        back.cubic_bezier_to(vb.pt(20.0, 6.0), vb.pt(22.0, 8.0 - k), vb.pt(20.0 + k, 6.0));
        back.line_to(vb.pt(12.1, 6.0));
        back.cubic_bezier_to(vb.pt(10.41, 5.1), vb.pt(11.35, 6.0), vb.pt(10.8, 5.65));
        back.line_to(vb.pt(9.6, 3.9));
        back.cubic_bezier_to(vb.pt(7.93, 3.0), vb.pt(9.2, 3.3), vb.pt(8.6, 3.0));
        back.line_to(vb.pt(4.0, 3.0));
        back.cubic_bezier_to(vb.pt(2.0, 5.0), vb.pt(4.0 - k, 3.0), vb.pt(2.0, 5.0 - k));
        back.line_to(vb.pt(2.0, 18.0));
        back.cubic_bezier_to(vb.pt(4.0, 20.0), vb.pt(2.0, 18.0 + k), vb.pt(4.0 - k, 20.0));
        back.close();
        paint_builder(back, color, window);
        return;
    }

    let rear_drop_y = motion::lerp(18.0, 10.2, s);
    back.move_to(vb.pt(4.0, 20.0));
    back.cubic_bezier_to(vb.pt(2.0, 18.0), vb.pt(4.0 - k, 20.0), vb.pt(2.0, 18.0 + k));
    back.line_to(vb.pt(2.0, 5.0));
    back.cubic_bezier_to(vb.pt(4.0, 3.0), vb.pt(2.0, 5.0 - k), vb.pt(4.0 - k, 3.0));
    back.line_to(vb.pt(7.93, 3.0));
    back.cubic_bezier_to(vb.pt(9.6, 3.9), vb.pt(8.6, 3.0), vb.pt(9.2, 3.3));
    back.line_to(vb.pt(10.41, 5.1));
    back.cubic_bezier_to(vb.pt(12.1, 6.0), vb.pt(10.8, 5.65), vb.pt(11.35, 6.0));
    back.line_to(vb.pt(right_x - 2.0, 6.0));
    back.cubic_bezier_to(
        vb.pt(right_x, 8.0),
        vb.pt(right_x - 2.0 + k, 6.0),
        vb.pt(right_x, 8.0 - k),
    );
    back.line_to(vb.pt(right_x, rear_drop_y));
    paint_builder(back, color, window);

    let flap_top_y = motion::lerp(8.0, 10.4, s);
    let flap_tl_x = motion::lerp(2.8, 6.6, s);
    let flap_tr_x = motion::lerp(22.0, 21.6, s);
    let flap_br_x = motion::lerp(20.0, 18.8, s);
    let flap_alpha = (s * 2.8).clamp(0.0, 1.0);

    let mut lower = vb.stroke(2.0);
    lower.move_to(vb.pt(flap_tr_x, flap_top_y + 1.4));
    lower.line_to(vb.pt(flap_br_x + 1.4, 18.6));
    lower.cubic_bezier_to(
        vb.pt(flap_br_x, 20.0),
        vb.pt(flap_br_x + 1.2, 19.45),
        vb.pt(flap_br_x + 0.75, 20.0),
    );
    lower.line_to(vb.pt(4.0, 20.0));
    paint_builder(lower, color, window);

    let mut flap = vb.stroke(2.0);
    flap.move_to(vb.pt(motion::lerp(2.0, 3.2, s), motion::lerp(18.0, 19.4, s)));
    flap.line_to(vb.pt(flap_tl_x, flap_top_y + 1.1));
    flap.cubic_bezier_to(
        vb.pt(flap_tl_x + 1.4, flap_top_y),
        vb.pt(flap_tl_x + 0.25, flap_top_y + 0.35),
        vb.pt(flap_tl_x + 0.8, flap_top_y),
    );
    flap.line_to(vb.pt(flap_tr_x - 1.2, flap_top_y));
    flap.cubic_bezier_to(
        vb.pt(flap_tr_x, flap_top_y + 1.4),
        vb.pt(flap_tr_x - 0.25, flap_top_y),
        vb.pt(flap_tr_x + 0.1, flap_top_y + 0.65),
    );
    paint_builder(flap, color.opacity(flap_alpha), window);
}

fn paint_maximize(t: f32, bounds: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let Some(vb) = Vb::new(bounds, 24.0) else {
        return;
    };
    let d = motion::ease_out_back(t) * 1.25;
    let k = 2.0 * CIRCLE_KAPPA;
    let mut pb = vb.stroke(2.0);

    pb.move_to(vb.pt(8.0 - d, 3.0 - d));
    pb.line_to(vb.pt(5.0 - d, 3.0 - d));
    pb.cubic_bezier_to(
        vb.pt(3.0 - d, 5.0 - d),
        vb.pt(5.0 - d - k, 3.0 - d),
        vb.pt(3.0 - d, 5.0 - d - k),
    );
    pb.line_to(vb.pt(3.0 - d, 8.0 - d));

    pb.move_to(vb.pt(21.0 + d, 8.0 - d));
    pb.line_to(vb.pt(21.0 + d, 5.0 - d));
    pb.cubic_bezier_to(
        vb.pt(19.0 + d, 3.0 - d),
        vb.pt(21.0 + d, 5.0 - d - k),
        vb.pt(19.0 + d + k, 3.0 - d),
    );
    pb.line_to(vb.pt(16.0 + d, 3.0 - d));

    pb.move_to(vb.pt(3.0 - d, 16.0 + d));
    pb.line_to(vb.pt(3.0 - d, 19.0 + d));
    pb.cubic_bezier_to(
        vb.pt(5.0 - d, 21.0 + d),
        vb.pt(3.0 - d, 19.0 + d + k),
        vb.pt(5.0 - d - k, 21.0 + d),
    );
    pb.line_to(vb.pt(8.0 - d, 21.0 + d));

    pb.move_to(vb.pt(16.0 + d, 21.0 + d));
    pb.line_to(vb.pt(19.0 + d, 21.0 + d));
    pb.cubic_bezier_to(
        vb.pt(21.0 + d, 19.0 + d),
        vb.pt(19.0 + d + k, 21.0 + d),
        vb.pt(21.0 + d, 19.0 + d + k),
    );
    pb.line_to(vb.pt(21.0 + d, 16.0 + d));

    paint_builder(pb, color, window);
}

fn paint_minimize(t: f32, bounds: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let Some(vb) = Vb::new(bounds, 24.0) else {
        return;
    };
    let d = motion::ease_out_back(t) * 1.15;
    let k = 2.0 * CIRCLE_KAPPA;
    let mut pb = vb.stroke(2.0);

    pb.move_to(vb.pt(8.0 + d, 3.0 + d));
    pb.line_to(vb.pt(8.0 + d, 6.0 + d));
    pb.cubic_bezier_to(
        vb.pt(6.0 + d, 8.0 + d),
        vb.pt(8.0 + d, 6.0 + d + k),
        vb.pt(6.0 + d + k, 8.0 + d),
    );
    pb.line_to(vb.pt(3.0 + d, 8.0 + d));

    pb.move_to(vb.pt(21.0 - d, 8.0 + d));
    pb.line_to(vb.pt(18.0 - d, 8.0 + d));
    pb.cubic_bezier_to(
        vb.pt(16.0 - d, 6.0 + d),
        vb.pt(18.0 - d - k, 8.0 + d),
        vb.pt(16.0 - d, 6.0 + d + k),
    );
    pb.line_to(vb.pt(16.0 - d, 3.0 + d));

    pb.move_to(vb.pt(3.0 + d, 16.0 - d));
    pb.line_to(vb.pt(6.0 + d, 16.0 - d));
    pb.cubic_bezier_to(
        vb.pt(8.0 + d, 18.0 - d),
        vb.pt(6.0 + d + k, 16.0 - d),
        vb.pt(8.0 + d, 18.0 - d - k),
    );
    pb.line_to(vb.pt(8.0 + d, 21.0 - d));

    pb.move_to(vb.pt(16.0 - d, 21.0 - d));
    pb.line_to(vb.pt(16.0 - d, 18.0 - d));
    pb.cubic_bezier_to(
        vb.pt(18.0 - d, 16.0 - d),
        vb.pt(16.0 - d, 18.0 - d - k),
        vb.pt(18.0 - d - k, 16.0 - d),
    );
    pb.line_to(vb.pt(21.0 - d, 16.0 - d));

    paint_builder(pb, color, window);
}

fn paint_close(t: f32, bounds: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let Some(vb) = Vb::new(bounds, 24.0) else {
        return;
    };
    let angle = motion::ease_out_back(t) * FRAC_PI_2;
    let sc = 1.0 - (t * PI).sin() * 0.08;
    let c = [12.0, 12.0];
    let mut pb = vb.stroke(2.0);
    pb.move_to(vb.p(xform([18.0, 6.0], c, angle, sc, [0.0, 0.0])));
    pb.line_to(vb.p(xform([6.0, 18.0], c, angle, sc, [0.0, 0.0])));
    pb.move_to(vb.p(xform([6.0, 6.0], c, angle, sc, [0.0, 0.0])));
    pb.line_to(vb.p(xform([18.0, 18.0], c, angle, sc, [0.0, 0.0])));
    paint_builder(pb, color, window);
}

fn paint_wand_sparkles(t: f32, bounds: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let Some(vb) = Vb::new(bounds, 24.0) else {
        return;
    };
    let expo = motion::EASE_OUT_EXPO.eval(t);
    let wave = (t * PI).sin();

    let wand_pivot = [5.0, 19.0];
    let wand_wave = (-6.5_f32 * wave).to_radians();
    let wand_center = rot_around([12.0, 12.0], wand_pivot, wand_wave);

    let mut wand = vb.stroke(2.0);
    add_rotated_rounded_rect(
        &mut wand,
        vb,
        wand_center,
        [24.6, 2.6],
        1.1,
        -FRAC_PI_4 + wand_wave,
    );
    wand.move_to(vb.p(rot_around([14.0, 7.0], wand_pivot, wand_wave)));
    wand.line_to(vb.p(rot_around([17.0, 10.0], wand_pivot, wand_wave)));
    paint_builder(wand, color, window);

    let mut sp = vb.stroke(2.0);
    let draw_sparkle = |pb: &mut PathBuilder, cx: f32, cy: f32, arm: f32, rot: f32, sc: f32| {
        let c = [cx, cy];
        pb.move_to(vb.p(xform([cx, cy - arm], c, rot, sc, [0.0, 0.0])));
        pb.line_to(vb.p(xform([cx, cy + arm], c, rot, sc, [0.0, 0.0])));
        pb.move_to(vb.p(xform([cx - arm, cy], c, rot, sc, [0.0, 0.0])));
        pb.line_to(vb.p(xform([cx + arm, cy], c, rot, sc, [0.0, 0.0])));
    };
    draw_sparkle(&mut sp, 5.0, 8.0, 2.0, expo * FRAC_PI_4, 1.0 + 0.22 * wave);
    draw_sparkle(
        &mut sp,
        19.0,
        16.0,
        2.0,
        -expo * FRAC_PI_4,
        1.0 + 0.22 * wave,
    );
    draw_sparkle(
        &mut sp,
        10.0,
        3.0 - 0.35 * wave,
        1.0,
        expo * FRAC_PI_2,
        1.0 + 0.30 * wave,
    );
    paint_builder(sp, color, window);
}

fn paint_audio_lines(t: f32, bounds: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let Some(vb) = Vb::new(bounds, 24.0) else {
        return;
    };
    let smooth = motion::EASE_IN_OUT.eval(t);
    let envelope = (t * PI).sin();

    const BARS: [(f32, f32, f32, f32, f32); 6] = [
        (2.0, 10.0, 13.0, 2.6, 0.0),
        (6.0, 6.0, 17.0, 7.2, 0.85),
        (10.0, 3.0, 21.0, 6.2, 1.7),
        (14.0, 8.0, 15.0, 8.0, 2.55),
        (18.0, 5.0, 18.0, 4.4, 3.4),
        (22.0, 10.0, 13.0, 2.8, 4.25),
    ];

    let mut pb = vb.stroke(2.0);
    for (x, y_top, y_bot, target_hh, phase) in BARS {
        let cy = (y_top + y_bot) * 0.5;
        let rest_hh = (y_bot - y_top) * 0.5;
        let ripple = (t * TAU + phase).sin() * 2.4 * envelope;
        let hh = (motion::lerp(rest_hh, target_hh, smooth) + ripple).clamp(1.2, 9.2);
        pb.move_to(vb.pt(x, cy - hh));
        pb.line_to(vb.pt(x, cy + hh));
    }
    paint_builder(pb, color, window);
}

fn paint_archive(t: f32, bounds: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let Some(vb) = Vb::new(bounds, 24.0) else {
        return;
    };
    let smooth = motion::EASE_IN_OUT.eval(t);
    let spring = motion::ease_out_back(t);
    let k = 2.0 * CIRCLE_KAPPA;

    // Redesign for strong readability at 14px:
    // Box body drops slightly downward while the lid tilts boldly open (-9°),
    // opening a clear gap where a draft sheet edge peeks up and the handle
    // widens cleanly.
    let body_dy = 1.75 * smooth;
    let mut body = vb.stroke(2.0);
    body.move_to(vb.pt(4.0, 8.0 + body_dy));
    body.line_to(vb.pt(4.0, 19.0 + body_dy));
    body.cubic_bezier_to(
        vb.pt(6.0, 21.0 + body_dy),
        vb.pt(4.0, 19.0 + body_dy + k),
        vb.pt(6.0 - k, 21.0 + body_dy),
    );
    body.line_to(vb.pt(18.0, 21.0 + body_dy));
    body.cubic_bezier_to(
        vb.pt(20.0, 19.0 + body_dy),
        vb.pt(18.0 + k, 21.0 + body_dy),
        vb.pt(20.0, 19.0 + body_dy + k),
    );
    body.line_to(vb.pt(20.0, 8.0 + body_dy));

    let slot_extra = 1.7 * spring;
    body.move_to(vb.pt(10.0 - slot_extra, 12.0 + body_dy));
    body.line_to(vb.pt(14.0 + slot_extra, 12.0 + body_dy));
    paint_builder(body, color, window);

    // Peeking draft sheet line inside the opened gap (invisible at rest).
    if t > 0.14 {
        let peek = motion::EASE_OUT_EXPO.eval(((t - 0.14) / 0.86).clamp(0.0, 1.0));
        let mut sheet = vb.stroke(1.9);
        let sheet_y = motion::lerp(9.6, 8.55, peek);
        let half_w = 4.6 * peek;
        sheet.move_to(vb.pt(12.0 - half_w, sheet_y));
        sheet.line_to(vb.pt(12.0 + half_w, sheet_y));
        paint_builder(sheet, color.opacity(peek), window);
    }

    // Lid lifts and tilts cleanly open while staying inside [0, 24].
    let lid_cy = motion::lerp(5.5, 4.9, spring);
    let lid_tilt = (-8.5_f32 * spring).to_radians();
    let mut lid = vb.stroke(2.0);
    add_rotated_rounded_rect(&mut lid, vb, [12.0, lid_cy], [20.0, 5.0], 1.0, lid_tilt);
    paint_builder(lid, color, window);
}

fn paint_clock(t: f32, bounds: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let Some(vb) = Vb::new(bounds, 24.0) else {
        return;
    };
    let expo = motion::EASE_OUT_EXPO.eval(t);
    let wave = (t * PI).sin();

    // Redesign for strong readability at 14px:
    // Full 360° clockwise minute sweep + 60° hour advance + crisp rim pulse.
    let min_rot = expo * TAU;
    let hr_rot = expo * FRAC_PI_3;
    let c = [12.0, 12.0];
    let rim_r = 10.0 + 0.55 * wave;

    let mut pb = vb.stroke(2.0);
    add_circle_contour(&mut pb, vb, 12.0, 12.0, rim_r);
    pb.move_to(vb.p(rot_around([12.0, 6.0], c, min_rot)));
    pb.line_to(vb.p(c));
    pb.line_to(vb.p(rot_around([16.0, 14.0], c, hr_rot)));
    paint_builder(pb, color, window);

    if t > 0.05 {
        let mut hub = vb.fill(FillRule::NonZero);
        add_circle_contour(&mut hub, vb, 12.0, 12.0, 1.3 * motion::EASE_IN_OUT.eval(t));
        paint_builder(hub, color, window);
    }
}

fn paint_square_terminal(t: f32, bounds: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let Some(vb) = Vb::new(bounds, 24.0) else {
        return;
    };
    let expo = motion::EASE_OUT_EXPO.eval(t);

    // Exact paths from `square-terminal.svg`:
    // rect(x=3, y=3, w=18, h=18, rx=2), prompt `m7 11 2-2-2-2`, cursor `M11 13 h4`.
    //
    // Calm, non-flashing motion tuned for 14px legibility: outer frame stays
    // rock-steady while the `>` prompt and `_` cursor glide smoothly down onto
    // the next line at steady full opacity, making room for a previous command
    // line to draw cleanly across the upper row.
    let mut pb = vb.stroke(2.0);
    add_rotated_rounded_rect(&mut pb, vb, [12.0, 12.0], [18.0, 18.0], 2.0, 0.0);

    let prompt_dx = 0.8 * expo;
    let prompt_dy = 4.0 * expo;
    pb.move_to(vb.pt(7.0 + prompt_dx, 11.0 + prompt_dy));
    pb.line_to(vb.pt(9.0 + prompt_dx, 9.0 + prompt_dy));
    pb.line_to(vb.pt(7.0 + prompt_dx, 7.0 + prompt_dy));

    let cursor_dx = 1.2 * expo;
    let cursor_dy = 3.5 * expo;
    pb.move_to(vb.pt(11.0 + cursor_dx, 13.0 + cursor_dy));
    pb.line_to(vb.pt(15.0 + cursor_dx, 13.0 + cursor_dy));
    paint_builder(pb, color, window);

    if t > 0.18 {
        let line_t = ((t - 0.18) / 0.82).clamp(0.0, 1.0);
        let typed = motion::EASE_OUT_EXPO.eval(line_t);
        let alpha = (line_t * 2.5).clamp(0.0, 1.0);
        let mut cmd = vb.stroke(1.85);
        cmd.move_to(vb.pt(7.0, 7.2));
        cmd.line_to(vb.pt(7.0 + 9.5 * typed, 7.2));
        paint_builder(cmd, color.opacity(alpha), window);
    }
}

fn paint_arrow_down(t: f32, bounds: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let Some(vb) = Vb::new(bounds, 24.0) else {
        return;
    };
    let spring = motion::ease_out_back(t);
    let wave = (t * PI).sin();
    let shift = (2.0 * spring + 0.9 * wave).min(3.0);
    let stretch = 1.15 * wave;

    // Exact paths from `lucide-arrow-down` (`IconName::ArrowDown`):
    // shaft (12, 5) -> (12, 19), chevron (5, 12) -> (12, 19) -> (19, 12).
    let tip_y = 19.0 + shift;
    let tail_y = (5.0 + shift - stretch).max(2.0);
    let wing_y = tip_y - 7.0;

    let mut pb = vb.stroke(2.0);
    pb.move_to(vb.pt(12.0, tail_y));
    pb.line_to(vb.pt(12.0, tip_y));
    pb.move_to(vb.pt(5.0, wing_y));
    pb.line_to(vb.pt(12.0, tip_y));
    pb.line_to(vb.pt(19.0, wing_y));
    paint_builder(pb, color, window);
}

fn paint_arrow_horizontal(
    t: f32,
    dir: f32,
    bounds: Bounds<Pixels>,
    color: Hsla,
    window: &mut Window,
) {
    let Some(vb) = Vb::new(bounds, 24.0) else {
        return;
    };
    let spring = motion::ease_out_back(t);
    let wave = (t * PI).sin();
    let shift = dir * (1.85 * spring + 0.75 * wave);
    let stretch = 0.8 * wave;

    // Exact paths from `arrow-left.svg` (dir = -1) and `arrow-right.svg` (dir = +1).
    let mut pb = vb.stroke(2.0);
    if dir < 0.0 {
        // Left: tip (5,12), wings (12,5)/(12,19), shaft (19,12)->(5,12)
        pb.move_to(vb.pt(12.0 + shift, 5.0));
        pb.line_to(vb.pt(5.0 + shift, 12.0));
        pb.line_to(vb.pt(12.0 + shift, 19.0));
        pb.move_to(vb.pt((19.0 + shift + stretch).min(22.0), 12.0));
        pb.line_to(vb.pt(5.0 + shift, 12.0));
    } else {
        // Right: shaft (5,12)->(19,12), wings (12,5)/(12,19), tip (19,12)
        pb.move_to(vb.pt((5.0 + shift - stretch).max(2.0), 12.0));
        pb.line_to(vb.pt(19.0 + shift, 12.0));
        pb.move_to(vb.pt(12.0 + shift, 5.0));
        pb.line_to(vb.pt(19.0 + shift, 12.0));
        pb.line_to(vb.pt(12.0 + shift, 19.0));
    }
    paint_builder(pb, color, window);
}

fn paint_bot(t: f32, bounds: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let Some(vb) = Vb::new(bounds, 24.0) else {
        return;
    };
    let wave = (t * PI).sin();
    let bob = -0.95 * wave;
    let antenna_rot = (16.0_f32 * (t * TAU).sin() * (1.0 - 0.35 * t)).to_radians();
    let blink_raw = (1.0 - (t - 0.50).abs() / 0.25).clamp(0.0, 1.0);
    let blink = blink_raw * blink_raw * (3.0 - 2.0 * blink_raw);

    // Exact geometry from `bot.svg`:
    // Antenna M12 8 V4 H8, head rect(4,8,16,12,rx=2), ears M2 14 h2 / M20 14 h2,
    // eyes M9 13 v2 / M15 13 v2.
    let mut pb = vb.stroke(2.0);
    let pivot = [12.0, 8.0 + bob];
    pb.move_to(vb.p(pivot));
    pb.line_to(vb.p(rot_around([12.0, 4.0 + bob], pivot, antenna_rot)));
    pb.line_to(vb.p(rot_around([8.0, 4.0 + bob], pivot, antenna_rot)));

    add_rotated_rounded_rect(&mut pb, vb, [12.0, 14.0 + bob], [16.0, 12.0], 2.0, 0.0);

    pb.move_to(vb.pt(2.0, 14.0 + bob));
    pb.line_to(vb.pt(4.0, 14.0 + bob));
    pb.move_to(vb.pt(20.0, 14.0 + bob));
    pb.line_to(vb.pt(22.0, 14.0 + bob));

    let eye_hh = motion::lerp(1.0, 0.05, blink);
    pb.move_to(vb.pt(9.0, 14.0 + bob - eye_hh));
    pb.line_to(vb.pt(9.0, 14.0 + bob + eye_hh));
    pb.move_to(vb.pt(15.0, 14.0 + bob - eye_hh));
    pb.line_to(vb.pt(15.0, 14.0 + bob + eye_hh));
    paint_builder(pb, color, window);
}

fn paint_monitor(t: f32, bounds: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let Some(vb) = Vb::new(bounds, 24.0) else {
        return;
    };
    let wave = (t * PI).sin();
    let lift = -0.85 * wave;

    // Exact geometry from `icons/vibex/monitor.svg`:
    // rect(2,3,20,14,rx=2), base (8,21)->(16,21), stand (12,17)->(12,21).
    let mut pb = vb.stroke(2.0);
    add_rotated_rounded_rect(&mut pb, vb, [12.0, 10.0 + lift], [20.0, 14.0], 2.0, 0.0);
    pb.move_to(vb.pt(12.0, 17.0 + lift));
    pb.line_to(vb.pt(12.0, 21.0));
    pb.move_to(vb.pt(8.0, 21.0));
    pb.line_to(vb.pt(16.0, 21.0));
    paint_builder(pb, color, window);

    // Subtle scan/activity line sweeping inside the display on hover.
    if t > 0.05 {
        let sweep = motion::EASE_OUT_EXPO.eval(t);
        let mut screen = vb.stroke(1.8);
        screen.move_to(vb.pt(6.0, 10.0 + lift));
        screen.line_to(vb.pt(6.0 + 12.0 * sweep, 10.0 + lift));
        paint_builder(screen, color.opacity((t * 2.0).clamp(0.0, 1.0)), window);
    }
}

fn paint_smartphone(t: f32, bounds: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let Some(vb) = Vb::new(bounds, 24.0) else {
        return;
    };
    // Exact geometry from `icons/vibex/smartphone.svg`:
    // rect(5,2,14,20,rx=2) + bottom dot (12, 18).
    let wiggle = (11.0_f32 * (t * TAU * 1.5).sin() * (1.0 - 0.35 * t)).to_radians();
    let mut pb = vb.stroke(2.0);
    add_rotated_rounded_rect(&mut pb, vb, [12.0, 12.0], [14.0, 20.0], 2.0, wiggle);
    paint_builder(pb, color, window);

    let dot_pos = rot_around([12.0, 18.0], [12.0, 12.0], wiggle);
    let dot_r = 1.15 + 0.55 * (t * PI).sin();
    let mut dot = vb.fill(FillRule::NonZero);
    add_circle_contour(&mut dot, vb, dot_pos[0], dot_pos[1], dot_r);
    paint_builder(dot, color, window);
}

fn paint_ellipsis(t: f32, bounds: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let Some(vb) = Vb::new(bounds, 24.0) else {
        return;
    };
    // Exact positions from `ellipsis.svg`: circles at x = 5, 12, 19, y = 12.
    let xs = [5.0_f32, 12.0, 19.0];
    let mut pb = vb.fill(FillRule::NonZero);
    for (idx, x) in xs.into_iter().enumerate() {
        let start = idx as f32 * 0.16;
        let local = ((t - start) / 0.62).clamp(0.0, 1.0);
        let bounce = (local * PI).sin();
        let cy = 12.0 - 3.2 * bounce;
        let r = 1.7 + 0.45 * bounce;
        add_circle_contour(&mut pb, vb, x, cy, r);
    }
    paint_builder(pb, color, window);
}

fn paint_funnel(t: f32, bounds: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let Some(vb) = Vb::new(bounds, 24.0) else {
        return;
    };
    let wave = (t * PI).sin();
    let angle = (-11.0_f32 * wave).to_radians();
    let shift = [0.0, -0.8 * wave];
    let pivot = [12.0, 9.0];
    let m = |p: [f32; 2]| vb.p(xform(p, pivot, angle, 1.0, shift));

    // Exact silhouette matching `funnel.svg`:
    let mut pb = vb.stroke(2.0);
    pb.move_to(m([3.0, 3.0]));
    pb.line_to(m([21.0, 3.0]));
    pb.cubic_bezier_to(m([21.65, 4.6]), m([21.8, 3.0]), m([22.1, 4.0]));
    pb.line_to(m([14.4, 12.7]));
    pb.cubic_bezier_to(m([14.0, 14.0]), m([14.1, 13.1]), m([14.0, 13.5]));
    pb.line_to(m([14.0, 21.0]));
    pb.line_to(m([10.0, 19.6]));
    pb.line_to(m([10.0, 14.0]));
    pb.cubic_bezier_to(m([9.6, 12.7]), m([10.0, 13.5]), m([9.9, 13.1]));
    pb.line_to(m([2.35, 4.6]));
    pb.cubic_bezier_to(m([3.0, 3.0]), m([1.9, 4.0]), m([2.2, 3.0]));
    pb.close();
    paint_builder(pb, color, window);

    // Filtered droplet falling cleanly from the spout mid-hover.
    if t > 0.10 && t < 0.96 {
        let s = ((t - 0.10) / 0.86).clamp(0.0, 1.0);
        let drop_y = motion::lerp(19.6, 22.3, motion::EASE_OUT_EXPO.eval(s));
        let mut drop = vb.fill(FillRule::NonZero);
        add_circle_contour(&mut drop, vb, 12.0, drop_y, 1.2);
        paint_builder(drop, color.opacity((s * PI).sin()), window);
    }
}

fn paint_chevrons_pair(
    t: f32,
    inward: bool,
    bounds: Bounds<Pixels>,
    color: Hsla,
    window: &mut Window,
) {
    let Some(vb) = Vb::new(bounds, 24.0) else {
        return;
    };
    let spring = motion::ease_out_back(t);
    let mut pb = vb.stroke(2.0);
    if inward {
        // Exact `chevrons-left-right.svg`: `m4 7 5 5-5 5` and `m20 7-5 5 5 5`
        // (point toward center -> pinch inward on hover).
        let d = 2.1 * spring;
        pb.move_to(vb.pt(4.0 + d, 7.0));
        pb.line_to(vb.pt(9.0 + d, 12.0));
        pb.line_to(vb.pt(4.0 + d, 17.0));

        pb.move_to(vb.pt(20.0 - d, 7.0));
        pb.line_to(vb.pt(15.0 - d, 12.0));
        pb.line_to(vb.pt(20.0 - d, 17.0));
    } else {
        // Exact `chevrons-right-left.svg`: `m9 7-5 5 5 5` and `m15 7 5 5-5 5`
        // (point outward -> spread apart on hover).
        let d = 2.0 * spring;
        pb.move_to(vb.pt(9.0 - d, 7.0));
        pb.line_to(vb.pt(4.0 - d, 12.0));
        pb.line_to(vb.pt(9.0 - d, 17.0));

        pb.move_to(vb.pt(15.0 + d, 7.0));
        pb.line_to(vb.pt(20.0 + d, 12.0));
        pb.line_to(vb.pt(15.0 + d, 17.0));
    }
    paint_builder(pb, color, window);
}

fn paint_crosshair(t: f32, bounds: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let Some(vb) = Vb::new(bounds, 16.0) else {
        return;
    };
    let spring = motion::ease_out_back(t);
    let wave = (t * PI).sin();

    // Exact 16×16 proportions from `icons/vibex/crosshair.svg`:
    // circle(8,8,r=6), stroke=1.2, 4 ticks at radius 3..6.
    let c = [8.0, 8.0];
    let ring_r = 6.0 + 0.4 * wave;
    let rot = spring * FRAC_PI_4;
    let lock = 0.7 * motion::EASE_IN_OUT.eval(t);

    let mut pb = vb.stroke(1.2);
    add_circle_contour(&mut pb, vb, 8.0, 8.0, ring_r);
    for (p0, p1) in [
        ([14.0 - lock, 8.0], [11.0 - lock, 8.0]),
        ([2.0 + lock, 8.0], [5.0 + lock, 8.0]),
        ([8.0, 2.0 + lock], [8.0, 5.0 + lock]),
        ([8.0, 14.0 - lock], [8.0, 11.0 - lock]),
    ] {
        pb.move_to(vb.p(rot_around(p0, c, rot)));
        pb.line_to(vb.p(rot_around(p1, c, rot)));
    }
    paint_builder(pb, color, window);

    if t > 0.08 {
        let dot_r = 1.15 * motion::ease_out_back(((t - 0.08) / 0.92).clamp(0.0, 1.0)).max(0.0);
        if dot_r > 0.1 {
            let mut center = vb.fill(FillRule::NonZero);
            add_circle_contour(&mut center, vb, 8.0, 8.0, dot_r);
            paint_builder(center, color, window);
        }
    }
}

fn paint_layers(t: f32, bounds: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let Some(vb) = Vb::new(bounds, 24.0) else {
        return;
    };
    let spring = motion::ease_out_back(t);
    let smooth = motion::EASE_IN_OUT.eval(t);
    let wave = (t * PI).sin();

    // Exact paths from `icons/vibex/layers.svg`:
    // Top rounded diamond `(2..22, 2..12)` plus two lower chevrons at `y=12`
    // and `y=17`. On hover the top layer lifts with a light tilt while the
    // lower stack settles downward, opening clear separation at 14px.
    let dy_top = -0.85 * spring;
    let angle_top = (-5.5_f32 * wave).to_radians();
    let top_pivot = [12.0, 7.0];
    let mt = |p: [f32; 2]| vb.p(xform(p, top_pivot, angle_top, 1.0, [0.0, dy_top]));

    let mut pb = vb.stroke(2.0);
    pb.move_to(mt([12.83, 2.18]));
    pb.cubic_bezier_to(mt([11.17, 2.18]), mt([12.28, 1.93]), mt([11.72, 1.93]));
    pb.line_to(mt([2.6, 6.08]));
    pb.cubic_bezier_to(mt([2.6, 7.91]), mt([1.8, 6.45]), mt([1.8, 7.55]));
    pb.line_to(mt([11.18, 11.82]));
    pb.cubic_bezier_to(mt([12.84, 11.82]), mt([11.72, 12.07]), mt([12.28, 12.07]));
    pb.line_to(mt([21.42, 7.92]));
    pb.cubic_bezier_to(mt([21.42, 6.09]), mt([22.2, 7.55]), mt([22.2, 6.45]));
    pb.close();

    let add_chevron = |pb: &mut PathBuilder, y: f32| {
        pb.move_to(vb.pt(2.0, y));
        pb.cubic_bezier_to(
            vb.pt(2.58, y + 0.91),
            vb.pt(2.0, y + 0.42),
            vb.pt(2.24, y + 0.75),
        );
        pb.line_to(vb.pt(11.18, y + 4.82));
        pb.cubic_bezier_to(
            vb.pt(12.83, y + 4.82),
            vb.pt(11.72, y + 5.07),
            vb.pt(12.28, y + 5.07),
        );
        pb.line_to(vb.pt(21.41, y + 0.92));
        pb.cubic_bezier_to(
            vb.pt(22.0, y),
            vb.pt(21.76, y + 0.75),
            vb.pt(22.0, y + 0.42),
        );
    };

    add_chevron(&mut pb, 12.0 + 1.5 * smooth);
    add_chevron(&mut pb, 17.0 + 0.7 * smooth);
    paint_builder(pb, color, window);
}

fn paint_columns_2(t: f32, bounds: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let Some(vb) = Vb::new(bounds, 24.0) else {
        return;
    };
    let spring = motion::ease_out_back(t);

    // Exact paths from `icons/vibex/columns-2.svg`:
    // rect(x=3, y=3, w=18, h=18, rx=2) with vertical divider M12 3 v18.
    let mut pb = vb.stroke(2.0);
    add_rotated_rounded_rect(&mut pb, vb, [12.0, 12.0], [18.0, 18.0], 2.0, 0.0);

    let div_x = 12.0 + 3.6 * spring;
    pb.move_to(vb.pt(div_x, 3.0));
    pb.line_to(vb.pt(div_x, 21.0));
    paint_builder(pb, color, window);
}

fn paint_globe(t: f32, bounds: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let Some(vb) = Vb::new(bounds, 24.0) else {
        return;
    };
    let smooth = motion::EASE_IN_OUT.eval(t);

    // Exact paths from `lucide-globe`:
    // Outer circle (12, 12, r=10), equator (2, 12) -> (22, 12), and central
    // meridian ellipse with half-width 4.0 at y = 12 (`sin(theta0) = 0.4`).
    // Sweeping `theta` by -PI rotates the meridian smoothly across the sphere
    // with exact two-quarter-ellipse Bézier arcs that never leave the rim.
    let theta0 = 0.4_f32.asin();
    let bx = 10.0 * (theta0 - PI * smooth).sin();
    let ky = 10.0 * CIRCLE_KAPPA;

    let mut pb = vb.stroke(2.0);
    add_circle_contour(&mut pb, vb, 12.0, 12.0, 10.0);
    pb.move_to(vb.pt(2.0, 12.0));
    pb.line_to(vb.pt(22.0, 12.0));

    let add_meridian_arc = |pb: &mut PathBuilder, half_w: f32| {
        let kx = half_w * CIRCLE_KAPPA;
        pb.move_to(vb.pt(12.0, 2.0));
        pb.cubic_bezier_to(
            vb.pt(12.0 + half_w, 12.0),
            vb.pt(12.0 + kx, 2.0),
            vb.pt(12.0 + half_w, 12.0 - ky),
        );
        pb.cubic_bezier_to(
            vb.pt(12.0, 22.0),
            vb.pt(12.0 + half_w, 12.0 + ky),
            vb.pt(12.0 + kx, 22.0),
        );
    };
    add_meridian_arc(&mut pb, -bx);
    add_meridian_arc(&mut pb, bx);
    paint_builder(pb, color, window);
}

fn paint_file(t: f32, bounds: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let Some(vb) = Vb::new(bounds, 24.0) else {
        return;
    };
    let wave = (t * PI).sin();
    let dy = -0.65 * wave;
    let k = 2.0 * CIRCLE_KAPPA;

    // Exact paths from `lucide-file`:
    // M15 2 H6 a2 2 0 0 0-2 2 v16 a2 2 0 0 0 2 2 h12 a2 2 0 0 0 2-2 V7 Z
    // M14 2 v4 a2 2 0 0 0 2 2 h4
    let mut pb = vb.stroke(2.0);
    pb.move_to(vb.pt(15.0, 2.0 + dy));
    pb.line_to(vb.pt(6.0, 2.0 + dy));
    pb.cubic_bezier_to(
        vb.pt(4.0, 4.0 + dy),
        vb.pt(6.0 - k, 2.0 + dy),
        vb.pt(4.0, 4.0 + dy - k),
    );
    pb.line_to(vb.pt(4.0, 20.0 + dy));
    pb.cubic_bezier_to(
        vb.pt(6.0, 22.0 + dy),
        vb.pt(4.0, 20.0 + dy + k),
        vb.pt(6.0 - k, 22.0 + dy),
    );
    pb.line_to(vb.pt(18.0, 22.0 + dy));
    pb.cubic_bezier_to(
        vb.pt(20.0, 20.0 + dy),
        vb.pt(18.0 + k, 22.0 + dy),
        vb.pt(20.0, 20.0 + dy + k),
    );
    pb.line_to(vb.pt(20.0, 7.0 + dy));
    pb.close();

    pb.move_to(vb.pt(14.0, 2.0 + dy));
    pb.line_to(vb.pt(14.0, 6.0 + dy));
    pb.cubic_bezier_to(
        vb.pt(16.0, 8.0 + dy),
        vb.pt(14.0, 6.0 + dy + k),
        vb.pt(16.0 - k, 8.0 + dy),
    );
    pb.line_to(vb.pt(20.0, 8.0 + dy));
    paint_builder(pb, color, window);

    if t > 0.05 {
        let l1 = motion::EASE_OUT_EXPO.eval(((t - 0.05) / 0.70).clamp(0.0, 1.0));
        let l2 = motion::EASE_OUT_EXPO.eval(((t - 0.22) / 0.78).clamp(0.0, 1.0));
        let alpha = (t * 2.4).clamp(0.0, 1.0);
        let mut lines = vb.stroke(1.85);
        if l1 > 0.02 {
            lines.move_to(vb.pt(8.0, 13.0 + dy));
            lines.line_to(vb.pt(8.0 + 8.0 * l1, 13.0 + dy));
        }
        if l2 > 0.02 {
            lines.move_to(vb.pt(8.0, 17.0 + dy));
            lines.line_to(vb.pt(8.0 + 5.5 * l2, 17.0 + dy));
        }
        paint_builder(lines, color.opacity(alpha), window);
    }
}

fn paint_folder_open(t: f32, bounds: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let Some(vb) = Vb::new(bounds, 24.0) else {
        return;
    };
    let spring = motion::ease_out_back(t);
    let k = 2.0 * CIRCLE_KAPPA;

    // Exact silhouette from `lucide-folder-open`:
    // Back folder shell `(2..20, 3..20)` plus angled front flap starting at
    // `(6, 14) -> (9.24, 10) -> (20, 10) -> (21.94, 12.5) -> (20.4, 18.5) -> (18.45, 20)`.
    // On hover the front flap opens slightly lower/wider while the rear tab lifts.
    let back_dy = -0.55 * spring;
    let flap_dy = 1.25 * spring;
    let flap_dx = 0.75 * spring;

    let mut pb = vb.stroke(2.0);
    // Back body + tab
    pb.move_to(vb.pt(4.0, 20.0));
    pb.cubic_bezier_to(vb.pt(2.0, 18.0), vb.pt(4.0 - k, 20.0), vb.pt(2.0, 18.0 + k));
    pb.line_to(vb.pt(2.0, 5.0 + back_dy));
    pb.cubic_bezier_to(
        vb.pt(4.0, 3.0 + back_dy),
        vb.pt(2.0, 5.0 + back_dy - k),
        vb.pt(4.0 - k, 3.0 + back_dy),
    );
    pb.line_to(vb.pt(7.9, 3.0 + back_dy));
    pb.cubic_bezier_to(
        vb.pt(9.59, 3.9 + back_dy),
        vb.pt(8.6, 3.0 + back_dy),
        vb.pt(9.2, 3.3 + back_dy),
    );
    pb.line_to(vb.pt(10.4, 5.1 + back_dy));
    pb.cubic_bezier_to(
        vb.pt(12.07, 6.0 + back_dy),
        vb.pt(10.8, 5.65 + back_dy),
        vb.pt(11.35, 6.0 + back_dy),
    );
    pb.line_to(vb.pt(18.0, 6.0 + back_dy));
    pb.cubic_bezier_to(
        vb.pt(20.0, 8.0 + back_dy),
        vb.pt(18.0 + k, 6.0 + back_dy),
        vb.pt(20.0, 8.0 + back_dy - k),
    );
    pb.line_to(vb.pt(20.0, 10.0 + flap_dy));

    // Front open flap
    pb.move_to(vb.pt(6.0 - 0.3 * spring, 14.0 + flap_dy * 0.65));
    pb.line_to(vb.pt(7.5 + flap_dx * 0.4, 11.1 + flap_dy));
    pb.cubic_bezier_to(
        vb.pt(9.24 + flap_dx * 0.5, 10.0 + flap_dy),
        vb.pt(7.9 + flap_dx * 0.4, 10.4 + flap_dy),
        vb.pt(8.5 + flap_dx * 0.5, 10.0 + flap_dy),
    );
    pb.line_to(vb.pt(20.0 + flap_dx * 0.5, 10.0 + flap_dy));
    pb.cubic_bezier_to(
        vb.pt(21.94 + flap_dx * 0.6, 12.5 + flap_dy),
        vb.pt(21.3 + flap_dx * 0.5, 10.0 + flap_dy),
        vb.pt(22.25 + flap_dx * 0.6, 11.25 + flap_dy),
    );
    pb.line_to(vb.pt(20.4 + flap_dx * 0.3, 18.5));
    pb.cubic_bezier_to(vb.pt(18.45, 20.0), vb.pt(20.1, 19.4), vb.pt(19.3, 20.0));
    pb.line_to(vb.pt(4.0, 20.0));
    paint_builder(pb, color, window);
}

fn paint_file_plus(t: f32, bounds: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let Some(vb) = Vb::new(bounds, 24.0) else {
        return;
    };
    let angle = motion::ease_out_back(t) * FRAC_PI_2;
    let sc = 1.0 + (t * PI).sin() * 0.10;
    let k = 2.0 * CIRCLE_KAPPA;
    let k1 = CIRCLE_KAPPA;

    // Exact paths from `icons/vibex/file-plus.svg`:
    let mut pb = vb.stroke(2.0);
    pb.move_to(vb.pt(6.0, 22.0));
    pb.cubic_bezier_to(vb.pt(4.0, 20.0), vb.pt(6.0 - k, 22.0), vb.pt(4.0, 20.0 + k));
    pb.line_to(vb.pt(4.0, 4.0));
    pb.cubic_bezier_to(vb.pt(6.0, 2.0), vb.pt(4.0, 4.0 - k), vb.pt(6.0 - k, 2.0));
    pb.line_to(vb.pt(14.0, 2.0));
    pb.cubic_bezier_to(vb.pt(15.704, 2.706), vb.pt(14.7, 2.0), vb.pt(15.25, 2.25));
    pb.line_to(vb.pt(19.292, 6.294));
    pb.cubic_bezier_to(vb.pt(20.0, 8.0), vb.pt(19.75, 6.75), vb.pt(20.0, 7.3));
    pb.line_to(vb.pt(20.0, 20.0));
    pb.cubic_bezier_to(
        vb.pt(18.0, 22.0),
        vb.pt(20.0, 20.0 + k),
        vb.pt(18.0 + k, 22.0),
    );
    pb.close();

    pb.move_to(vb.pt(14.0, 2.0));
    pb.line_to(vb.pt(14.0, 7.0));
    pb.cubic_bezier_to(
        vb.pt(15.0, 8.0),
        vb.pt(14.0, 7.0 + k1),
        vb.pt(15.0 - k1, 8.0),
    );
    pb.line_to(vb.pt(20.0, 8.0));

    // Centered `+` at (12, 15) rotating 90° smoothly on hover.
    let c = [12.0, 15.0];
    pb.move_to(vb.p(xform([9.0, 15.0], c, angle, sc, [0.0, 0.0])));
    pb.line_to(vb.p(xform([15.0, 15.0], c, angle, sc, [0.0, 0.0])));
    pb.move_to(vb.p(xform([12.0, 18.0], c, angle, sc, [0.0, 0.0])));
    pb.line_to(vb.p(xform([12.0, 12.0], c, angle, sc, [0.0, 0.0])));
    paint_builder(pb, color, window);
}

fn paint_folder_plus(t: f32, bounds: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let Some(vb) = Vb::new(bounds, 24.0) else {
        return;
    };
    let angle = motion::ease_out_back(t) * FRAC_PI_2;
    let wave = (t * PI).sin();
    let sc = 1.0 + wave * 0.10;
    let dy = -0.45 * wave;
    let k = 2.0 * CIRCLE_KAPPA;

    // Exact paths from `icons/vibex/folder-plus.svg`:
    let mut pb = vb.stroke(2.0);
    pb.move_to(vb.pt(20.0, 20.0 + dy));
    pb.cubic_bezier_to(
        vb.pt(22.0, 18.0 + dy),
        vb.pt(20.0 + k, 20.0 + dy),
        vb.pt(22.0, 18.0 + dy + k),
    );
    pb.line_to(vb.pt(22.0, 8.0 + dy));
    pb.cubic_bezier_to(
        vb.pt(20.0, 6.0 + dy),
        vb.pt(22.0, 8.0 + dy - k),
        vb.pt(20.0 + k, 6.0 + dy),
    );
    pb.line_to(vb.pt(12.1, 6.0 + dy));
    pb.cubic_bezier_to(
        vb.pt(10.41, 5.1 + dy),
        vb.pt(11.35, 6.0 + dy),
        vb.pt(10.8, 5.65 + dy),
    );
    pb.line_to(vb.pt(9.6, 3.9 + dy));
    pb.cubic_bezier_to(
        vb.pt(7.93, 3.0 + dy),
        vb.pt(9.2, 3.3 + dy),
        vb.pt(8.6, 3.0 + dy),
    );
    pb.line_to(vb.pt(4.0, 3.0 + dy));
    pb.cubic_bezier_to(
        vb.pt(2.0, 5.0 + dy),
        vb.pt(4.0 - k, 3.0 + dy),
        vb.pt(2.0, 5.0 + dy - k),
    );
    pb.line_to(vb.pt(2.0, 18.0 + dy));
    pb.cubic_bezier_to(
        vb.pt(4.0, 20.0 + dy),
        vb.pt(2.0, 18.0 + dy + k),
        vb.pt(4.0 - k, 20.0 + dy),
    );
    pb.close();

    // Centered `+` at (12, 13) rotating 90° smoothly on hover.
    let c = [12.0, 13.0 + dy];
    pb.move_to(vb.p(xform([9.0, 13.0 + dy], c, angle, sc, [0.0, 0.0])));
    pb.line_to(vb.p(xform([15.0, 13.0 + dy], c, angle, sc, [0.0, 0.0])));
    pb.move_to(vb.p(xform([12.0, 10.0 + dy], c, angle, sc, [0.0, 0.0])));
    pb.line_to(vb.p(xform([12.0, 16.0 + dy], c, angle, sc, [0.0, 0.0])));
    paint_builder(pb, color, window);
}

fn paint_chevrons_right(t: f32, bounds: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let Some(vb) = Vb::new(bounds, 24.0) else {
        return;
    };
    let spring = motion::ease_out_back(t);
    let d_back = 1.9 * spring;
    let d_front = 2.6 * spring;

    // Exact paths from `icons/vibex/chevrons-right.svg`:
    // `m6 17 5-5-5-5` and `m13 17 5-5-5-5`.
    let mut pb = vb.stroke(2.0);
    pb.move_to(vb.pt(6.0 + d_back, 17.0));
    pb.line_to(vb.pt(11.0 + d_back, 12.0));
    pb.line_to(vb.pt(6.0 + d_back, 7.0));

    pb.move_to(vb.pt(13.0 + d_front, 17.0));
    pb.line_to(vb.pt(18.0 + d_front, 12.0));
    pb.line_to(vb.pt(13.0 + d_front, 7.0));
    paint_builder(pb, color, window);
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_VECTOR_KINDS: [AnimatedIconKind; 37] = [
        AnimatedIconKind::Plus,
        AnimatedIconKind::MessageSquare,
        AnimatedIconKind::MessageLinesFill,
        AnimatedIconKind::BotCircleFill,
        AnimatedIconKind::Extensions,
        AnimatedIconKind::Speedometer,
        AnimatedIconKind::GitBranch,
        AnimatedIconKind::Workflow,
        AnimatedIconKind::Search,
        AnimatedIconKind::Folder,
        AnimatedIconKind::Maximize,
        AnimatedIconKind::Minimize,
        AnimatedIconKind::Close,
        AnimatedIconKind::WandSparkles,
        AnimatedIconKind::AudioLines,
        AnimatedIconKind::Archive,
        AnimatedIconKind::Clock,
        AnimatedIconKind::SquareTerminal,
        AnimatedIconKind::ArrowLeft,
        AnimatedIconKind::ArrowRight,
        AnimatedIconKind::ArrowDown,
        AnimatedIconKind::Bot,
        AnimatedIconKind::Monitor,
        AnimatedIconKind::Smartphone,
        AnimatedIconKind::Ellipsis,
        AnimatedIconKind::Funnel,
        AnimatedIconKind::ChevronsLeftRight,
        AnimatedIconKind::ChevronsRightLeft,
        AnimatedIconKind::Crosshair,
        AnimatedIconKind::Layers,
        AnimatedIconKind::Columns2,
        AnimatedIconKind::Globe,
        AnimatedIconKind::File,
        AnimatedIconKind::FolderOpen,
        AnimatedIconKind::FilePlus,
        AnimatedIconKind::FolderPlus,
        AnimatedIconKind::ChevronsRight,
    ];

    #[test]
    fn bot_circle_fill_capsule_matches_source_svg_coordinates() {
        let tilt = -0.151_27_f32;
        let (s, c) = tilt.sin_cos();
        let center = [12.226_f32, 9.0856_f32];
        let map = |u: f32, v: f32| [center[0] + u * c - v * s, center[1] + u * s + v * c];
        let top_left = map(-1.0, -1.5);
        let bot_left = map(-1.0, 1.5);
        assert!((top_left[0] - 11.0114).abs() < 0.01, "x={}", top_left[0]);
        assert!((top_left[1] - 7.7535).abs() < 0.01, "y={}", top_left[1]);
        assert!((bot_left[0] - 11.4635).abs() < 0.01, "x={}", bot_left[0]);
        assert!((bot_left[1] - 10.7192).abs() < 0.01, "y={}", bot_left[1]);
    }

    #[test]
    fn geometry_primitives_build_valid_paths() {
        let bounds = Bounds::new(point(px(0.0), px(0.0)), size(px(18.0), px(18.0)));
        let vb = Vb::new(bounds, 24.0).expect("valid viewbox");

        let mut circle = vb.fill(FillRule::EvenOdd);
        add_circle_contour(&mut circle, vb, 12.0, 12.0, 11.0);
        add_tilted_capsule(&mut circle, vb, [12.226, 9.0856], -0.151_27, 1.5, 1.0, 1.0);
        assert!(circle.build().is_ok());

        let mut rect = vb.stroke(2.0);
        add_rotated_rounded_rect(&mut rect, vb, [12.0, 12.0], [10.0, 10.0], 2.0, FRAC_PI_4);
        assert!(rect.build().is_ok());

        let mut arc = vb.stroke(2.0);
        add_arc(&mut arc, vb, [12.0, 13.0], 9.0, 2.35, 5.27, true);
        assert!(arc.build().is_ok());
    }

    #[test]
    fn animated_icon_clamps_progress_and_covers_all_vector_kinds() {
        for kind in ALL_VECTOR_KINDS {
            let lo = AnimatedIcon::new(kind, -0.5);
            let hi = AnimatedIcon::new(kind, 1.8);
            assert_eq!(lo.progress, 0.0);
            assert_eq!(hi.progress, 1.0);
            assert!(lo.hover_key.is_none());

            let keyed = AnimatedIcon::for_hover_key(kind, "test-hover-key");
            assert_eq!(keyed.hover_key.as_deref(), Some("test-hover-key"));
        }
    }

    #[gpui::test]
    fn hover_icon_host_splices_without_rebuilding_cached_parent(cx: &mut gpui::TestAppContext) {
        struct CachedToolbar {
            renders: Rc<Cell<usize>>,
            version: usize,
        }

        impl Render for CachedToolbar {
            fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                self.renders.set(self.renders.get() + 1);
                let _version = self.version;
                div().size_full().child(hover_icon_wrapper(
                    "test-cached-hover-icon",
                    cx.entity_id(),
                    AnimatedIcon::for_hover_key(AnimatedIconKind::Search, "test-cached-hover-icon")
                        .size(px(16.0)),
                ))
            }
        }

        struct Shell {
            toolbar: Entity<CachedToolbar>,
        }

        impl Render for Shell {
            fn render(
                &mut self,
                _window: &mut Window,
                _cx: &mut Context<Self>,
            ) -> impl IntoElement {
                div().size_full().child(
                    self.toolbar
                        .clone()
                        .cached(StyleRefinement::default().size_full()),
                )
            }
        }

        let parent_renders = Rc::new(Cell::new(0));
        let toolbar = cx.new({
            let parent_renders = parent_renders.clone();
            move |_| CachedToolbar {
                renders: parent_renders,
                version: 0,
            }
        });
        let (_, cx) = cx.add_window_view({
            let toolbar = toolbar.clone();
            move |_, _| Shell { toolbar }
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        assert_eq!(parent_renders.get(), 1);

        // Parent rebuild updates HoverIconSpec via Rc<RefCell<...>> without touching entity via cx.
        cx.update(|_, cx| {
            toolbar.update(cx, |this, cx| {
                this.version += 1;
                cx.notify();
            });
        });
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        assert_eq!(parent_renders.get(), 2);

        // Trigger a pure-icon hover flip and step frames: HoverIconHost must splice
        // in place without rebuilding the cached parent toolbar.
        cx.update(|window, cx| {
            let win_id = window.window_handle().window_id();
            motion::set_hover("test-cached-hover-icon", true, false, toolbar.entity_id());
            motion::notify_hover_icon_host(win_id, "test-cached-hover-icon", cx);
            let _ = window.draw(cx);
        });
        for _ in 0..3 {
            cx.background_executor
                .advance_clock(std::time::Duration::from_millis(32));
            cx.run_until_parked();
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
        }
        assert_eq!(
            parent_renders.get(),
            2,
            "hovering a pure-icon AnimatedIcon::for_hover_key must not rebuild its cached parent"
        );
    }
}
