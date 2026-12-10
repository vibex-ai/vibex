//! Platform-neutral 3D-to-2D frame projection and standalone SVG rendering for
//! volumetric bot avatars.
//!
//! Produces a lightweight [`AvatarFrame`] that can be painted directly onto
//! native canvases (Desktop GPUI / NSH `tiny-skia`, iOS CoreGraphics, Android
//! Skia) or serialized to crisp standalone SVG markup for compact badges and
//! remote clients.

use std::fmt::Write as _;

use vibex_core::BotAvatarColor;

use crate::bot::bot_color_palette;

use super::motion::{AvatarPose, EyeLook, OrbitRibbon, StateMarkPose};
use super::path::{Pt, loops_to_svg_path};
use super::spec::BASE_EYE_RADIUS;
use super::volume::{AvatarVolume, EyeShape, SliceFillRule};

/// RGBA color with floating-point alpha (`0.0..=1.0`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AvatarRgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: f32,
}

impl AvatarRgba {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 1.0 }
    }

    pub const fn rgba(r: u8, g: u8, b: u8, a: f32) -> Self {
        Self { r, g, b, a }
    }

    pub fn with_alpha(self, a: f32) -> Self {
        Self {
            a: (self.a * a).clamp(0.0, 1.0),
            ..self
        }
    }

    pub fn mix(self, other: Self, t: f32) -> Self {
        let u = t.clamp(0.0, 1.0);
        let lerp_u8 = |a: u8, b: u8| -> u8 {
            (a as f32 + (b as f32 - a as f32) * u)
                .round()
                .clamp(0.0, 255.0) as u8
        };
        Self {
            r: lerp_u8(self.r, other.r),
            g: lerp_u8(self.g, other.g),
            b: lerp_u8(self.b, other.b),
            a: self.a + (other.a - self.a) * u,
        }
    }

    pub fn to_hex(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }
}

/// Harmonized volumetric shading palette derived from a Bot's semantic color.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AvatarRenderPalette {
    /// Deepest rear slice shade (ambient-occluded back shell).
    pub body_back: AvatarRgba,
    /// Midplane silhouette shade.
    pub body_mid: AvatarRgba,
    /// Primary silhouette body shade.
    pub body_front: AvatarRgba,
    /// Soft highlight tint.
    pub body_crown: AvatarRgba,
    /// High-contrast eye fill/stroke color.
    pub eye_ink: AvatarRgba,
    /// Subtle eye catchlight reflection color.
    pub eye_catchlight: AvatarRgba,
    /// Three-band gradient tones for orbiting ribbons (`Working` / `Celebration`).
    pub ribbon_bands: [(AvatarRgba, AvatarRgba); 3],
    /// Volumetric mark shading (`NeedsYou` exclamation / `Thinking` dots).
    pub mark_back: AvatarRgba,
    pub mark_front: AvatarRgba,
    /// Soft circular avatar backing surface and rim stroke.
    pub badge_bg: AvatarRgba,
    pub badge_border: AvatarRgba,
}

impl AvatarRenderPalette {
    pub fn from_bot_color(color: BotAvatarColor, dark: bool) -> Self {
        let white = AvatarRgba::rgb(255, 255, 255);
        let black = AvatarRgba::rgb(10, 14, 22);
        let dark_ink = AvatarRgba::rgb(15, 23, 42);
        let light_ink = AvatarRgba::rgb(248, 250, 252);
        let (tile, accent) = match color {
            BotAvatarColor::Custom { r, g, b } => {
                let exact = AvatarRgba::rgb(r, g, b);
                (exact.mix(black, 0.22), exact)
            }
            _ => {
                let p = bot_color_palette(color);
                (
                    AvatarRgba::rgb(p.tile_rgb.0, p.tile_rgb.1, p.tile_rgb.2),
                    AvatarRgba::rgb(p.accent_rgb.0, p.accent_rgb.1, p.accent_rgb.2),
                )
            }
        };

        // Obsidian and Slate need brighter lift in dark mode so their 3D
        // silhouette reads crisply against dark surfaces.
        let (body_back, body_mid, body_front, body_crown, eye_ink, eye_catchlight) = match color {
            BotAvatarColor::Custom { r, g, b } => {
                let front = AvatarRgba::rgb(r, g, b);
                let lum =
                    0.2126 * front.r as f32 + 0.7152 * front.g as f32 + 0.0722 * front.b as f32;
                let mid = if dark && lum < 36.0 {
                    front.mix(AvatarRgba::rgb(64, 78, 102), 0.22)
                } else {
                    front.mix(black, 0.24)
                };
                let back = front.mix(black, 0.44);
                let crown = if dark && lum < 36.0 {
                    front.mix(white, 0.22)
                } else {
                    front.mix(white, 0.14)
                };
                let (ink, catch) = if lum > 152.0 {
                    (dark_ink, white.with_alpha(0.76))
                } else {
                    (light_ink, white.with_alpha(0.38))
                };
                (back, mid, front, crown, ink, catch)
            }
            BotAvatarColor::Monochrome => {
                if dark {
                    (
                        AvatarRgba::rgb(156, 163, 175),
                        AvatarRgba::rgb(209, 213, 219),
                        AvatarRgba::rgb(245, 245, 247),
                        AvatarRgba::rgb(255, 255, 255),
                        AvatarRgba::rgb(17, 17, 20),
                        white.with_alpha(0.82),
                    )
                } else {
                    (
                        AvatarRgba::rgb(6, 6, 8),
                        AvatarRgba::rgb(15, 15, 18),
                        AvatarRgba::rgb(24, 24, 27),
                        AvatarRgba::rgb(63, 63, 70),
                        AvatarRgba::rgb(250, 250, 252),
                        white.with_alpha(0.45),
                    )
                }
            }
            BotAvatarColor::Obsidian => {
                let mid = if dark {
                    AvatarRgba::rgb(52, 66, 88)
                } else {
                    AvatarRgba::rgb(30, 41, 59)
                };
                let front = mid.mix(AvatarRgba::rgb(100, 116, 139), 0.28);
                (
                    mid.mix(black, 0.34),
                    mid,
                    front,
                    front.mix(white, 0.14),
                    light_ink,
                    white.with_alpha(0.42),
                )
            }
            BotAvatarColor::Slate => {
                let mid = tile.mix(accent, 0.16);
                let front = tile.mix(accent, 0.56);
                (
                    tile.mix(black, 0.30),
                    mid,
                    front,
                    front.mix(white, 0.15),
                    light_ink,
                    white.with_alpha(0.42),
                )
            }
            BotAvatarColor::Amber => {
                let mid = tile.mix(accent, 0.26);
                let front = accent;
                (
                    tile.mix(black, 0.26),
                    mid,
                    front,
                    front.mix(white, 0.16),
                    dark_ink,
                    white.with_alpha(0.78),
                )
            }
            _ => {
                let mid = tile.mix(accent, 0.22);
                let front = tile.mix(accent, 0.68);
                let crown = front.mix(white, 0.14);
                let lum =
                    0.2126 * front.r as f32 + 0.7152 * front.g as f32 + 0.0722 * front.b as f32;
                let (ink, catch) = if lum > 152.0 {
                    (dark_ink, white.with_alpha(0.76))
                } else {
                    (light_ink, white.with_alpha(0.38))
                };
                (tile.mix(black, 0.28), mid, front, crown, ink, catch)
            }
        };

        let ribbon_bands = if color == BotAvatarColor::Monochrome {
            if dark {
                [
                    (
                        AvatarRgba::rgb(255, 255, 255),
                        AvatarRgba::rgb(212, 212, 216),
                    ),
                    (
                        AvatarRgba::rgb(244, 244, 245),
                        AvatarRgba::rgb(161, 161, 170),
                    ),
                    (
                        AvatarRgba::rgb(228, 228, 231),
                        AvatarRgba::rgb(255, 255, 255),
                    ),
                ]
            } else {
                [
                    (AvatarRgba::rgb(82, 82, 91), AvatarRgba::rgb(24, 24, 27)),
                    (AvatarRgba::rgb(161, 161, 170), AvatarRgba::rgb(39, 39, 42)),
                    (AvatarRgba::rgb(63, 63, 70), AvatarRgba::rgb(113, 113, 122)),
                ]
            }
        } else {
            [
                (accent.mix(white, 0.35), tile.mix(accent, 0.4)),
                (white.mix(accent, 0.45), accent),
                (tile.mix(white, 0.22), accent.mix(white, 0.5)),
            ]
        };

        let badge_bg = if color == BotAvatarColor::Monochrome {
            if dark {
                AvatarRgba::rgb(34, 36, 42)
            } else {
                AvatarRgba::rgb(238, 240, 244)
            }
        } else if dark {
            tile.mix(AvatarRgba::rgb(18, 22, 30), 0.76)
        } else {
            tile.mix(AvatarRgba::rgb(246, 248, 252), 0.84)
        };
        let badge_border = if color == BotAvatarColor::Monochrome {
            if dark {
                white.with_alpha(0.22)
            } else {
                AvatarRgba::rgb(24, 24, 27).with_alpha(0.18)
            }
        } else if dark {
            accent.mix(white, 0.22).with_alpha(0.28)
        } else {
            tile.with_alpha(0.22)
        };

        Self {
            body_back,
            body_mid,
            body_front,
            body_crown,
            eye_ink,
            eye_catchlight,
            ribbon_bands,
            mark_back: body_back,
            mark_front: body_crown,
            badge_bg,
            badge_border,
        }
    }
}

/// Optional radial gradient for state marks or accented vector fills.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SliceRadialGradient {
    /// Highlight focal center in `0..100` viewBox space.
    pub center: Pt,
    /// Outer falloff radius in `0..100` viewBox space.
    pub radius: f32,
    /// Soft key-light highlight at the focal center (0%).
    pub inner_color: AvatarRgba,
    /// Midtone stop (~56%).
    pub mid_color: AvatarRgba,
    /// Outer roll-off tone (100%).
    pub outer_color: AvatarRgba,
}

/// Single projected closed slice ready to fill on any 2D renderer.
#[derive(Debug, Clone)]
pub struct ProjectedSlice {
    /// Camera-space sort depth (smaller = farther back, larger = closer to viewer).
    pub depth_z: f32,
    pub fill: AvatarRgba,
    pub gradient: Option<SliceRadialGradient>,
    pub fill_rule: SliceFillRule,
    pub loops: Vec<Vec<Pt>>,
}

/// Projected 3D ribbon stroke segmented into back or front pass.
#[derive(Debug, Clone)]
pub struct ProjectedRibbon {
    pub points: Vec<Pt>,
    pub stroke_width: f32,
    pub start_color: AvatarRgba,
    pub end_color: AvatarRgba,
    pub opacity: f32,
}

/// Projected eye vector command (either a filled pill/oval or a rounded stroke curve).
#[derive(Debug, Clone)]
pub enum ProjectedEye {
    /// Filled rounded ellipse/pill polygon with optional subtle catchlight dot.
    Filled {
        polygon: Vec<Pt>,
        fill: AvatarRgba,
        catchlight: Option<(Pt, f32, AvatarRgba)>,
    },
    /// Stroked curve polyline (for happy arched eyes `^` or calm closed curves `u`).
    Stroked {
        points: Vec<Pt>,
        stroke_width: f32,
        stroke: AvatarRgba,
    },
}

/// Complete platform-neutral frame in `0..100` viewBox space.
#[derive(Debug, Clone)]
pub struct AvatarFrame {
    pub palette: AvatarRenderPalette,
    pub back_ribbons: Vec<ProjectedRibbon>,
    pub slices: Vec<ProjectedSlice>,
    pub eyes: Vec<ProjectedEye>,
    pub front_ribbons: Vec<ProjectedRibbon>,
}

/// 3x3 rotation matrix applied around the avatar pivot.
#[derive(Debug, Clone, Copy)]
struct Rot3 {
    m: [[f32; 3]; 3],
}

impl Rot3 {
    /// Composes `Rz(roll) * Rx(pitch) * Ry(yaw)`.
    fn from_euler(yaw: f32, pitch: f32, roll: f32) -> Self {
        let (sy, cy) = yaw.sin_cos();
        let (sx, cx) = pitch.sin_cos();
        let (sz, cz) = roll.sin_cos();

        // Ry then Rx
        let a00 = cy;
        let a01 = 0.0;
        let a02 = sy;
        let a10 = sx * sy;
        let a11 = cx;
        let a12 = -sx * cy;
        let a20 = -cx * sy;
        let a21 = sx;
        let a22 = cx * cy;

        // Then Rz
        Self {
            m: [
                [
                    cz * a00 - sz * a10,
                    cz * a01 - sz * a11,
                    cz * a02 - sz * a12,
                ],
                [
                    sz * a00 + cz * a10,
                    sz * a01 + cz * a11,
                    sz * a02 + cz * a12,
                ],
                [a20, a21, a22],
            ],
        }
    }

    #[inline]
    fn apply(&self, p: [f32; 3]) -> [f32; 3] {
        [
            self.m[0][0] * p[0] + self.m[0][1] * p[1] + self.m[0][2] * p[2],
            self.m[1][0] * p[0] + self.m[1][1] * p[1] + self.m[1][2] * p[2],
            self.m[2][0] * p[0] + self.m[2][1] * p[1] + self.m[2][2] * p[2],
        ]
    }

    /// Unit camera-forward direction expressed in model space (`R^T * (0, 0, 1)`).
    #[inline]
    fn view_dir_model(&self) -> [f32; 3] {
        self.m[2]
    }
}

/// Exact orthographic 3D projection from viewBox `(x, y, z)` to screen `0..100` viewBox.
#[inline]
#[allow(clippy::too_many_arguments)]
fn project_ortho(
    x: f32,
    y: f32,
    z: f32,
    vol_pivot: Pt,
    screen_pivot: Pt,
    rot: &Rot3,
    scale_x: f32,
    scale_y: f32,
    offset_x: f32,
    offset_y: f32,
    body_scale: f32,
) -> (Pt, f32) {
    let local = [
        (x - vol_pivot[0]) * scale_x,
        (y - vol_pivot[1]) * scale_y,
        z,
    ];
    let r = rot.apply(local);
    (
        [
            screen_pivot[0] + r[0] * body_scale + offset_x,
            screen_pivot[1] + r[1] * body_scale + offset_y,
        ],
        r[2],
    )
}

/// Projects a 3D [`AvatarVolume`] at the given [`AvatarPose`] into a 2D [`AvatarFrame`].
pub fn project_frame(
    volume: &AvatarVolume,
    pose: &AvatarPose,
    palette: AvatarRenderPalette,
) -> AvatarFrame {
    let mut back_ribbons = Vec::new();
    let mut front_ribbons = Vec::new();
    let mut slices = Vec::new();
    let mut eyes = Vec::new();

    let screen_pivot = [50.0, 50.0];
    let rot = Rot3::from_euler(pose.yaw, pose.pitch, pose.roll);

    // 1. Project pure-geometry multi-part 3D volume as a crisp flat-color union.
    if pose.body_presence > 0.03 {
        let body_scale = 0.84 * (0.35 + 0.65 * pose.body_presence);
        let alpha = pose.body_presence.clamp(0.0, 1.0);

        project_volume_parts(
            volume,
            pose,
            &rot,
            screen_pivot,
            body_scale,
            palette,
            alpha,
            &mut slices,
        );
        project_eyes(
            volume,
            pose,
            &rot,
            screen_pivot,
            body_scale,
            palette,
            alpha,
            &mut eyes,
        );
    }

    // 2. Project volumetric state marks (`Thinking` dots or `NeedsYou` exclamation).
    match pose.mark {
        StateMarkPose::None => {}
        StateMarkPose::Dots {
            opacity,
            hop_y,
            scales,
        } if opacity > 0.02 => {
            project_thinking_dots(opacity, hop_y, scales, palette, &mut slices);
        }
        StateMarkPose::Exclamation {
            opacity,
            hop_y,
            shake_x,
            roll,
            scale,
        } if opacity > 0.02 => {
            project_exclamation_mark(opacity, hop_y, shake_x, roll, scale, palette, &mut slices);
        }
        _ => {}
    }

    // Sort all slices back-to-front by camera-space Z.
    slices.sort_by(|a, b| a.depth_z.total_cmp(&b.depth_z));

    // 3. Project orbiting ribbons into back (z < 0) and front (z >= 0) passes.
    for ribbon in &pose.ribbons {
        if ribbon.opacity <= 0.02 {
            continue;
        }
        project_orbit_ribbon(
            ribbon,
            screen_pivot,
            pose.offset_x,
            pose.offset_y,
            palette,
            &mut back_ribbons,
            &mut front_ribbons,
        );
    }

    AvatarFrame {
        palette,
        back_ribbons,
        slices,
        eyes,
        front_ribbons,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveStack {
    Z,
    X,
    Y,
}

/// Projects all decomposed [`super::volume::VolumePart`]s using the dominant 3-axis
/// cross-section stack (`Z`, `X`, or `Y`) in a single crisp flat color so overlapping
/// multi-part solids fuse cleanly with zero seams, bands, or quad artifacts.
#[allow(clippy::too_many_arguments)]
fn project_volume_parts(
    volume: &AvatarVolume,
    pose: &AvatarPose,
    rot: &Rot3,
    screen_pivot: Pt,
    body_scale: f32,
    palette: AvatarRenderPalette,
    alpha: f32,
    out: &mut Vec<ProjectedSlice>,
) {
    let view_dir = rot.view_dir_model();
    let avx = view_dir[0].abs();
    let avy = view_dir[1].abs();
    let avz = view_dir[2].abs();
    let lateral_z = avx.hypot(avy);

    let fill = palette.body_front.with_alpha(alpha);
    let vol_pivot = volume.pivot;

    // During brief translucent morph-out transitions, emit only core midplane slices
    // so semi-transparent cross-sections do not double-blend.
    if alpha < 0.96 {
        for part in &volume.parts {
            let Some(core) = part.z_slices.first() else {
                continue;
            };
            let mut projected_loops = Vec::with_capacity(core.loops.len());
            for lp in &core.loops {
                let mut pts = Vec::with_capacity(lp.len());
                for &p in lp {
                    pts.push(
                        project_ortho(
                            p[0],
                            p[1],
                            0.0,
                            vol_pivot,
                            screen_pivot,
                            rot,
                            pose.scale_x,
                            pose.scale_y,
                            pose.offset_x,
                            pose.offset_y,
                            body_scale,
                        )
                        .0,
                    );
                }
                projected_loops.push(pts);
            }
            let center = part.bounds.center();
            let (_, depth_z) = project_ortho(
                center[0],
                center[1],
                0.0,
                vol_pivot,
                screen_pivot,
                rot,
                pose.scale_x,
                pose.scale_y,
                pose.offset_x,
                pose.offset_y,
                body_scale,
            );
            out.push(ProjectedSlice {
                depth_z,
                fill,
                gradient: None,
                fill_rule: core.fill_rule,
                loops: projected_loops,
            });
        }
        return;
    }

    let stack = if avz >= avx && avz >= avy {
        ActiveStack::Z
    } else if avx >= avy {
        ActiveStack::X
    } else {
        ActiveStack::Y
    };

    for part in &volume.parts {
        let center = part.bounds.center();
        match stack {
            ActiveStack::Z => {
                for slice in &part.z_slices {
                    // Cull Z-slices whose projected lateral displacement sits entirely behind
                    // the wider core outline.
                    if slice.inset > 0.0 && slice.at.abs() * lateral_z <= slice.inset * avz * 0.85 {
                        continue;
                    }
                    let mut projected_loops = Vec::with_capacity(slice.loops.len());
                    for lp in &slice.loops {
                        let mut pts = Vec::with_capacity(lp.len());
                        for &p in lp {
                            pts.push(
                                project_ortho(
                                    p[0],
                                    p[1],
                                    slice.at,
                                    vol_pivot,
                                    screen_pivot,
                                    rot,
                                    pose.scale_x,
                                    pose.scale_y,
                                    pose.offset_x,
                                    pose.offset_y,
                                    body_scale,
                                )
                                .0,
                            );
                        }
                        projected_loops.push(pts);
                    }
                    let (_, depth_z) = project_ortho(
                        center[0],
                        center[1],
                        slice.at,
                        vol_pivot,
                        screen_pivot,
                        rot,
                        pose.scale_x,
                        pose.scale_y,
                        pose.offset_x,
                        pose.offset_y,
                        body_scale,
                    );
                    out.push(ProjectedSlice {
                        depth_z,
                        fill,
                        gradient: None,
                        fill_rule: slice.fill_rule,
                        loops: projected_loops,
                    });
                }
            }
            ActiveStack::X => {
                for slice in &part.x_slices {
                    let mut projected_loops = Vec::with_capacity(slice.loops.len());
                    for lp in &slice.loops {
                        let mut pts = Vec::with_capacity(lp.len());
                        for &p in lp {
                            // X-slice loop point is `[z, y]` at plane `x = slice.at`.
                            pts.push(
                                project_ortho(
                                    slice.at,
                                    p[1],
                                    p[0],
                                    vol_pivot,
                                    screen_pivot,
                                    rot,
                                    pose.scale_x,
                                    pose.scale_y,
                                    pose.offset_x,
                                    pose.offset_y,
                                    body_scale,
                                )
                                .0,
                            );
                        }
                        projected_loops.push(pts);
                    }
                    let (_, depth_z) = project_ortho(
                        slice.at,
                        center[1],
                        0.0,
                        vol_pivot,
                        screen_pivot,
                        rot,
                        pose.scale_x,
                        pose.scale_y,
                        pose.offset_x,
                        pose.offset_y,
                        body_scale,
                    );
                    out.push(ProjectedSlice {
                        depth_z,
                        fill,
                        gradient: None,
                        fill_rule: slice.fill_rule,
                        loops: projected_loops,
                    });
                }
            }
            ActiveStack::Y => {
                for slice in &part.y_slices {
                    let mut projected_loops = Vec::with_capacity(slice.loops.len());
                    for lp in &slice.loops {
                        let mut pts = Vec::with_capacity(lp.len());
                        for &p in lp {
                            // Y-slice loop point is `[x, z]` at plane `y = slice.at`.
                            pts.push(
                                project_ortho(
                                    p[0],
                                    slice.at,
                                    p[1],
                                    vol_pivot,
                                    screen_pivot,
                                    rot,
                                    pose.scale_x,
                                    pose.scale_y,
                                    pose.offset_x,
                                    pose.offset_y,
                                    body_scale,
                                )
                                .0,
                            );
                        }
                        projected_loops.push(pts);
                    }
                    let (_, depth_z) = project_ortho(
                        center[0],
                        slice.at,
                        0.0,
                        vol_pivot,
                        screen_pivot,
                        rot,
                        pose.scale_x,
                        pose.scale_y,
                        pose.offset_x,
                        pose.offset_y,
                        body_scale,
                    );
                    out.push(ProjectedSlice {
                        depth_z,
                        fill,
                        gradient: None,
                        fill_rule: slice.fill_rule,
                        loops: projected_loops,
                    });
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn project_eyes(
    volume: &AvatarVolume,
    pose: &AvatarPose,
    rot: &Rot3,
    screen_pivot: Pt,
    body_scale: f32,
    palette: AvatarRenderPalette,
    alpha: f32,
    out: &mut Vec<ProjectedEye>,
) {
    let ep = volume.eye_plane;
    let vol_pivot = volume.pivot;
    let view_dir = rot.view_dir_model();
    let gaze_dx = pose.gaze[0].clamp(-1.0, 1.0) * ep.gaze_range[0];
    let gaze_dy = pose.gaze[1].clamp(-1.0, 1.0) * ep.gaze_range[1];
    let half_sep = ep.spacing * 0.5;
    let r_base = BASE_EYE_RADIUS * ep.scale;
    let look: EyeLook = pose.eyes;

    for side in [-1.0_f32, 1.0_f32] {
        let ex = ep.center[0] + side * half_sep + gaze_dx;
        let ey = ep.center[1] + gaze_dy;
        let (ez, dzdx, dzdy) = volume.sample_eye_surface(ex, ey);

        // Outward unit normal on the curved 3D front surface at this eye.
        let n_len = (dzdx * dzdx + dzdy * dzdy + 1.0).sqrt().max(1e-5);
        let n_local = [-dzdx / n_len, -dzdy / n_len, 1.0 / n_len];
        let facing = n_local[0] * view_dir[0] + n_local[1] * view_dir[1] + n_local[2] * view_dir[2];

        // Hide each eye cleanly as it wraps past the curved 3D limb.
        if facing <= 0.02 {
            continue;
        }
        let eye_alpha = (((facing - 0.02) / 0.12).clamp(0.0, 1.0)) * alpha;
        if eye_alpha <= 0.01 {
            continue;
        }

        let project_eye_pt = |lx: f32, ly: f32, dz: f32| -> Pt {
            let lift = 0.20 + dz * 0.25;
            let px = ex + lx + n_local[0] * lift;
            let py = ey + ly + n_local[1] * lift;
            let pz = ez + lx * dzdx + ly * dzdy + n_local[2] * lift;
            project_ortho(
                px,
                py,
                pz,
                vol_pivot,
                screen_pivot,
                rot,
                pose.scale_x,
                pose.scale_y,
                pose.offset_x,
                pose.offset_y,
                body_scale,
            )
            .0
        };

        let ink = palette.eye_ink.with_alpha(eye_alpha);
        let catchlight_col = palette
            .eye_catchlight
            .with_alpha((eye_alpha * (1.0 + look.perk * 0.45)).min(1.0));

        let side_wink = if side < 0.0 {
            (-look.wink).clamp(0.0, 1.0)
        } else {
            look.wink.clamp(0.0, 1.0)
        };

        // 1. Bright four-point starry eyes (`✦ ✦`)
        if look.star > 0.50 {
            let pop = ((look.star - 0.50) / 0.50).clamp(0.0, 1.0);
            let s = 0.74 + 0.26 * pop;
            let steps = 24_usize;
            let mut poly = Vec::with_capacity(steps);
            for i in 0..steps {
                let theta = (i as f32 / steps as f32) * std::f32::consts::TAU;
                let lobe = (2.0 * theta).cos().abs().powf(1.65);
                let rad = r_base * s * (0.50 + 0.94 * lobe);
                let lx = theta.cos() * rad;
                let ly = theta.sin() * rad * 1.08;
                poly.push(project_eye_pt(lx, ly, 0.3));
            }
            let cp = project_eye_pt(-r_base * 0.14 * s, -r_base * 0.14 * s, 0.5);
            out.push(ProjectedEye::Filled {
                polygon: poly,
                fill: ink,
                catchlight: Some((
                    cp,
                    (r_base * 0.36 * s * body_scale).max(0.95),
                    catchlight_col,
                )),
            });
            continue;
        }

        // 2. Plump warm heart eyes (`♥ ♥`)
        if look.heart > 0.50 {
            let pop = ((look.heart - 0.50) / 0.50).clamp(0.0, 1.0);
            let s = 0.74 + 0.26 * pop;
            let steps = 24_usize;
            let mut poly = Vec::with_capacity(steps);
            let scale_h = (r_base * 1.24 * s) / 13.5;
            for i in 0..steps {
                let theta = (i as f32 / steps as f32) * std::f32::consts::TAU;
                let sin_t = theta.sin();
                let x_raw = 16.0 * sin_t * sin_t * sin_t;
                let y_raw = -(13.0 * theta.cos()
                    - 5.0 * (2.0 * theta).cos()
                    - 2.0 * (3.0 * theta).cos()
                    - (4.0 * theta).cos());
                let lx = x_raw * scale_h;
                let ly = (y_raw - 1.8) * scale_h;
                poly.push(project_eye_pt(lx, ly, 0.3));
            }
            let cp = project_eye_pt(-r_base * 0.42 * s, -r_base * 0.34 * s, 0.5);
            out.push(ProjectedEye::Filled {
                polygon: poly,
                fill: ink,
                catchlight: Some((
                    cp,
                    (r_base * 0.28 * s * body_scale).max(0.85),
                    catchlight_col,
                )),
            });
            continue;
        }

        // 3. Laughing squeezed chevron eyes (`> <`)
        if look.laugh > 0.50 {
            let pop = ((look.laugh - 0.50) / 0.50).clamp(0.0, 1.0);
            let s = 0.78 + 0.22 * pop;
            let dir = -side;
            let w = r_base * 1.08 * s;
            let h = r_base * 0.88 * s;
            let local_pts = [
                (-dir * w * 0.85, -h),
                (dir * w * 0.28, -h * 0.34),
                (dir * w * 0.78, 0.0),
                (dir * w * 0.28, h * 0.34),
                (-dir * w * 0.85, h),
            ];
            let pts = local_pts
                .into_iter()
                .map(|(lx, ly)| project_eye_pt(lx, ly, 0.3))
                .collect();
            out.push(ProjectedEye::Stroked {
                points: pts,
                stroke_width: (r_base * 0.54 * body_scale).max(1.8),
                stroke: ink,
            });
            continue;
        }

        // 4. Startled / dizzy hollow ring eyes (`○ ○`)
        if look.ring > 0.50 {
            let pop = ((look.ring - 0.50) / 0.50).clamp(0.0, 1.0);
            let rad = r_base * (0.95 + 0.22 * pop) * (1.0 + look.perk.clamp(0.0, 1.35) * 0.14);
            let steps = 18_usize;
            let mut pts = Vec::with_capacity(steps + 1);
            for i in 0..=steps {
                let theta = (i as f32 / steps as f32) * std::f32::consts::TAU;
                let lx = theta.cos() * rad;
                let ly = theta.sin() * rad;
                pts.push(project_eye_pt(lx, ly, 0.3));
            }
            out.push(ProjectedEye::Stroked {
                points: pts,
                stroke_width: (r_base * 0.42 * body_scale).max(1.6),
                stroke: ink,
            });
            continue;
        }

        // 5. Happy arc (`^`), playful single-eye wink (`^`), or calm closed curve (`u`)
        if look.arc > 0.55 || look.closed > 0.55 || side_wink > 0.55 {
            let arc_strength = look.arc.max(side_wink);
            let is_arc = arc_strength >= look.closed;
            let strength = if is_arc { arc_strength } else { look.closed };
            let arch_sign = if is_arc { -1.0 } else { 1.0 };
            let width = r_base * 1.18;
            let height = r_base * 0.72 * strength;
            let mut pts = Vec::with_capacity(9);
            for i in 0..=8 {
                let u = i as f32 / 8.0;
                let lx = (u * 2.0 - 1.0) * width;
                let ly = arch_sign * (1.0 - (u * 2.0 - 1.0).powi(2)) * height;
                pts.push(project_eye_pt(lx, ly, 0.3));
            }
            out.push(ProjectedEye::Stroked {
                points: pts,
                stroke_width: (r_base * 0.52 * body_scale).max(1.8),
                stroke: ink,
            });
            continue;
        }

        // 6. Continuous parametric eye supporting TallBar / BoldPill / RoundDot / SoftOval
        let side_asym = (side * look.asym).clamp(-1.0, 1.0);
        let asym_wide = side_asym.max(0.0);
        let asym_squint = (-side_asym).max(0.0);

        let (rx_mul, ry_mul, use_stadium, show_catchlight) = match ep.shape {
            EyeShape::TallBar => (0.56_f32, 1.62_f32, true, false),
            EyeShape::BoldPill => (0.72_f32, 1.66_f32, true, false),
            EyeShape::RoundDot => (0.96_f32, 0.98_f32, false, true),
            EyeShape::SoftOval => (0.92_f32, 1.24_f32, false, true),
        };

        let perk = (look.perk + asym_wide * 0.42).clamp(0.0, 1.35);
        let blink_amt = look.blink.max(side_wink * 0.9).clamp(0.0, 1.0);
        let slit_x_boost = 0.16 + (1.0 - rx_mul).max(0.0) * 0.55;
        let blink_x_squash = if use_stadium {
            1.0 + blink_amt * 0.14
        } else {
            1.0
        };
        let rx =
            r_base * (rx_mul + look.slit * slit_x_boost) * (1.0 + perk * 0.24) * blink_x_squash;
        let open_ry = r_base * ry_mul * (1.0 - look.slit * 0.62) * (1.0 + perk * 0.28);
        let ry = (open_ry * (1.0 - blink_amt * 0.88)).max(r_base * 0.18);

        let upper_lid = (look.upper_lid + asym_squint * 0.46).clamp(0.0, 0.92);
        let lower_lid = look.lower_lid.clamp(0.0, 0.96);
        let brow = look.brow.clamp(-1.0, 1.0);
        let eye_y_shift = (-asym_wide * 0.18 + asym_squint * 0.14) * r_base;

        let shape_and_project = |sx: f32, sy: f32| -> Pt {
            let ux = (sx / rx.max(1e-4)).clamp(-1.0, 1.0);
            let mut uy = (sy / ry.max(1e-4)).clamp(-1.0, 1.0);

            let inner = -side * ux;
            let brow_cut = if brow > 0.0 {
                brow * (0.44 + 0.50 * inner) * 0.82
            } else {
                (-brow) * (0.44 - 0.50 * inner) * 0.82
            };
            let top_limit = (-1.0 + upper_lid * 0.94 + brow_cut).clamp(-1.0, 0.42);
            if uy < top_limit {
                uy = top_limit + (uy - top_limit) * 0.14;
            }

            if lower_lid > 0.01 {
                let arch_push = lower_lid * (0.46 + 0.62 * (1.0 - ux * ux));
                let bot_limit = (1.0 - arch_push).clamp(-0.22, 1.0);
                if uy > bot_limit {
                    uy = bot_limit;
                }
            }

            let lx = ux * rx;
            let ly = uy * ry + eye_y_shift;
            project_eye_pt(lx, ly, 0.3)
        };

        let mut poly = Vec::with_capacity(24);
        if use_stadium {
            let arc_steps = 10_usize;
            if ry >= rx {
                let straight = ry - rx;
                for i in 0..=arc_steps {
                    let theta = (i as f32 / arc_steps as f32) * std::f32::consts::PI;
                    poly.push(shape_and_project(
                        rx * theta.cos(),
                        straight + rx * theta.sin(),
                    ));
                }
                for i in 0..=arc_steps {
                    let theta =
                        std::f32::consts::PI + (i as f32 / arc_steps as f32) * std::f32::consts::PI;
                    poly.push(shape_and_project(
                        rx * theta.cos(),
                        -straight + rx * theta.sin(),
                    ));
                }
            } else {
                let straight = rx - ry;
                for i in 0..=arc_steps {
                    let theta = -std::f32::consts::FRAC_PI_2
                        + (i as f32 / arc_steps as f32) * std::f32::consts::PI;
                    poly.push(shape_and_project(
                        straight + ry * theta.cos(),
                        ry * theta.sin(),
                    ));
                }
                for i in 0..=arc_steps {
                    let theta = std::f32::consts::FRAC_PI_2
                        + (i as f32 / arc_steps as f32) * std::f32::consts::PI;
                    poly.push(shape_and_project(
                        -straight + ry * theta.cos(),
                        ry * theta.sin(),
                    ));
                }
            }
        } else {
            let steps = 20_usize;
            for i in 0..steps {
                let theta = (i as f32 / steps as f32) * std::f32::consts::TAU;
                poly.push(shape_and_project(theta.cos() * rx, theta.sin() * ry));
            }
        }

        let catchlight =
            if show_catchlight && blink_amt < 0.35 && look.slit < 0.55 && upper_lid < 0.82 {
                let lid_push = (upper_lid * 0.42 + brow.abs() * 0.22).clamp(0.0, 0.52);
                let cy_frac = (-0.32 + lid_push).min(0.10);
                let cp = project_eye_pt(-rx * 0.28, ry * cy_frac + eye_y_shift, 0.5);
                let max_r = (rx * 0.36 * body_scale).max(0.85);
                let cr = (r_base * (0.28 + perk * 0.16) * (1.0 - upper_lid * 0.25) * body_scale)
                    .clamp(0.85, max_r);
                Some((cp, cr, catchlight_col))
            } else {
                None
            };

        out.push(ProjectedEye::Filled {
            polygon: poly,
            fill: ink,
            catchlight,
        });
    }
}

fn project_thinking_dots(
    opacity: f32,
    hop_y: [f32; 3],
    scales: [f32; 3],
    palette: AvatarRenderPalette,
    slices: &mut Vec<ProjectedSlice>,
) {
    let xs = [30.0_f32, 50.0, 70.0];
    let base_r = 7.6_f32;

    for i in 0..3 {
        let cx = xs[i];
        let cy = 53.0 + hop_y[i];
        let r = base_r * scales[i];
        let front_poly = circle_polygon(cx, cy, r, 16);
        slices.push(ProjectedSlice {
            depth_z: 1102.0,
            fill: palette.body_front.with_alpha(opacity),
            gradient: None,
            fill_rule: SliceFillRule::NonZero,
            loops: vec![front_poly],
        });
    }
}

fn project_exclamation_mark(
    opacity: f32,
    hop_y: f32,
    shake_x: f32,
    roll: f32,
    scale: f32,
    palette: AvatarRenderPalette,
    slices: &mut Vec<ProjectedSlice>,
) {
    let (sr, cr) = roll.sin_cos();
    let transform = |pt: Pt| -> Pt {
        let dx = (pt[0] - 50.0) * scale;
        let dy = (pt[1] - 50.0) * scale;
        let rx = dx * cr - dy * sr;
        let ry = dx * sr + dy * cr;
        [50.0 + rx + shake_x, 50.0 + ry + hop_y]
    };

    let stem = rounded_capsule_polygon(50.0, 38.0, 7.6, 20.0)
        .into_iter()
        .map(transform)
        .collect::<Vec<_>>();
    let dot = circle_polygon(50.0, 72.0, 7.2, 16)
        .into_iter()
        .map(transform)
        .collect::<Vec<_>>();

    slices.push(ProjectedSlice {
        depth_z: 1102.0,
        fill: palette.body_front.with_alpha(opacity),
        gradient: None,
        fill_rule: SliceFillRule::NonZero,
        loops: vec![stem, dot],
    });
}

fn project_orbit_ribbon(
    ribbon: &OrbitRibbon,
    pivot: Pt,
    offset_x: f32,
    offset_y: f32,
    palette: AvatarRenderPalette,
    back_out: &mut Vec<ProjectedRibbon>,
    front_out: &mut Vec<ProjectedRibbon>,
) {
    let steps = 18_usize;
    let rot = Rot3::from_euler(0.0, ribbon.tilt_x, ribbon.tilt_z);
    let band = (ribbon.color_band as usize) % palette.ribbon_bands.len();
    let (start_color, end_color) = palette.ribbon_bands[band];

    let mut samples: Vec<(Pt, f32)> = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let u = i as f32 / steps as f32;
        let angle = ribbon.start_angle + ribbon.sweep_angle * u;
        let local = [
            angle.cos() * ribbon.radius,
            0.0,
            angle.sin() * ribbon.radius,
        ];
        let r = rot.apply(local);
        let focal = 260.0_f32;
        let persp = (focal / (focal - r[2])).clamp(0.78, 1.3);
        let sx = pivot[0] + r[0] * persp + offset_x;
        let sy = pivot[1] + r[1] * persp + offset_y;
        samples.push(([sx, sy], r[2]));
    }

    let mut run: Vec<Pt> = Vec::new();
    let mut run_front = samples.first().is_some_and(|s| s.1 >= 0.0);

    let flush = |pts: &mut Vec<Pt>,
                 is_front: bool,
                 back: &mut Vec<ProjectedRibbon>,
                 front: &mut Vec<ProjectedRibbon>| {
        if pts.len() >= 2 {
            let item = ProjectedRibbon {
                points: std::mem::take(pts),
                stroke_width: ribbon.thickness,
                start_color,
                end_color,
                opacity: ribbon.opacity,
            };
            if is_front {
                front.push(item);
            } else {
                back.push(item);
            }
        } else {
            pts.clear();
        }
    };

    for (pt, z) in samples {
        let is_front = z >= 0.0;
        if is_front != run_front && !run.is_empty() {
            let bridge = *run.last().unwrap();
            flush(&mut run, run_front, back_out, front_out);
            run.push(bridge);
            run_front = is_front;
        }
        run.push(pt);
    }
    flush(&mut run, run_front, back_out, front_out);
}

fn circle_polygon(cx: f32, cy: f32, r: f32, segments: usize) -> Vec<Pt> {
    let n = segments.max(8);
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let a = (i as f32 / n as f32) * std::f32::consts::TAU;
        out.push([cx + a.cos() * r, cy + a.sin() * r]);
    }
    out
}

fn rounded_capsule_polygon(cx: f32, cy: f32, half_w: f32, half_h: f32) -> Vec<Pt> {
    let r = half_w.min(half_h);
    let straight = (half_h - r).max(0.0);
    let mut out = Vec::with_capacity(18);
    for i in 0..=8 {
        let a = std::f32::consts::PI + (i as f32 / 8.0) * std::f32::consts::PI;
        out.push([cx + a.cos() * r, (cy - straight) + a.sin() * r]);
    }
    for i in 0..=8 {
        let a = (i as f32 / 8.0) * std::f32::consts::PI;
        out.push([cx + a.cos() * r, (cy + straight) + a.sin() * r]);
    }
    out
}

/// Serializes a projected [`AvatarFrame`] into standalone `0 0 100 100` SVG markup.
pub fn render_frame_svg(frame: &AvatarFrame, size_px: u32, include_badge: bool) -> String {
    render_frame_svg_with_outline(frame, size_px, include_badge, None, 0.0)
}

/// Renders a projected [`AvatarFrame`] to SVG, optionally adding a crisp
/// shape-hugging outer cutout stroke (used for overlapping group avatar stacks).
pub fn render_frame_svg_with_outline(
    frame: &AvatarFrame,
    size_px: u32,
    include_badge: bool,
    outline_hex: Option<&str>,
    outline_width: f32,
) -> String {
    let size = size_px.max(16);
    let mut svg = String::with_capacity(4096);
    let has_outline = outline_hex.is_some() && outline_width > 0.1;
    let view_box = if has_outline {
        let pad = (outline_width * 0.75).clamp(4.0, 18.0);
        let span = 100.0 + pad * 2.0;
        format!("{:.1} {:.1} {:.1} {:.1}", -pad, -pad, span, span)
    } else {
        "0 0 100 100".to_string()
    };
    let _ = write!(
        svg,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{size}\" height=\"{size}\" viewBox=\"{view_box}\" fill=\"none\">"
    );

    let total_ribbons = frame.back_ribbons.len() + frame.front_ribbons.len();
    let has_slice_gradients = frame.slices.iter().any(|s| s.gradient.is_some());
    if total_ribbons > 0 || has_slice_gradients {
        svg.push_str("<defs>");
        for (idx, r) in frame
            .back_ribbons
            .iter()
            .chain(frame.front_ribbons.iter())
            .enumerate()
        {
            let p0 = r.points.first().copied().unwrap_or([0.0, 50.0]);
            let p1 = r.points.last().copied().unwrap_or([100.0, 50.0]);
            let _ = write!(
                svg,
                "<linearGradient id=\"vr{idx}\" gradientUnits=\"userSpaceOnUse\" x1=\"{:.1}\" y1=\"{:.1}\" x2=\"{:.1}\" y2=\"{:.1}\">\
                 <stop offset=\"0%\" stop-color=\"{}\" stop-opacity=\"{:.2}\"/>\
                 <stop offset=\"100%\" stop-color=\"{}\" stop-opacity=\"{:.2}\"/>\
                 </linearGradient>",
                p0[0],
                p0[1],
                p1[0],
                p1[1],
                r.start_color.to_hex(),
                (r.start_color.a * r.opacity).clamp(0.0, 1.0),
                r.end_color.to_hex(),
                (r.end_color.a * r.opacity).clamp(0.0, 1.0),
            );
        }
        for (idx, slice) in frame.slices.iter().enumerate() {
            if let Some(g) = slice.gradient {
                let _ = write!(
                    svg,
                    "<radialGradient id=\"sg{idx}\" gradientUnits=\"userSpaceOnUse\" cx=\"{:.1}\" cy=\"{:.1}\" r=\"{:.1}\">\
                     <stop offset=\"0%\" stop-color=\"{}\" stop-opacity=\"{:.2}\"/>\
                     <stop offset=\"56%\" stop-color=\"{}\" stop-opacity=\"{:.2}\"/>\
                     <stop offset=\"100%\" stop-color=\"{}\" stop-opacity=\"{:.2}\"/>\
                     </radialGradient>",
                    g.center[0],
                    g.center[1],
                    g.radius,
                    g.inner_color.to_hex(),
                    g.inner_color.a,
                    g.mid_color.to_hex(),
                    g.mid_color.a,
                    g.outer_color.to_hex(),
                    g.outer_color.a,
                );
            }
        }
        svg.push_str("</defs>");
    }

    if include_badge {
        let _ = write!(
            svg,
            "<circle cx=\"50\" cy=\"50\" r=\"48\" fill=\"{}\" stroke=\"{}\" stroke-opacity=\"{:.2}\" stroke-width=\"1.8\"/>",
            frame.palette.badge_bg.to_hex(),
            frame.palette.badge_border.to_hex(),
            frame.palette.badge_border.a,
        );
    }

    for (idx, r) in frame.back_ribbons.iter().enumerate() {
        write_ribbon_svg(&mut svg, r, idx);
    }

    if let Some(stroke_hex) = outline_hex.filter(|_| has_outline) {
        for slice in &frame.slices {
            let d = loops_to_svg_path(&slice.loops);
            if d.is_empty() {
                continue;
            }
            let _ = write!(
                svg,
                "<path d=\"{d}\" fill=\"{stroke_hex}\" stroke=\"{stroke_hex}\" stroke-width=\"{:.1}\" stroke-linejoin=\"round\" stroke-linecap=\"round\"/>",
                outline_width,
            );
        }
    }

    for (idx, slice) in frame.slices.iter().enumerate() {
        let d = loops_to_svg_path(&slice.loops);
        if d.is_empty() {
            continue;
        }
        let rule = match slice.fill_rule {
            SliceFillRule::NonZero => "nonzero",
            SliceFillRule::EvenOdd => "evenodd",
        };
        if slice.gradient.is_some() {
            let _ = write!(
                svg,
                "<path d=\"{d}\" fill=\"url(#sg{idx})\" fill-rule=\"{rule}\"/>",
            );
        } else {
            let _ = write!(
                svg,
                "<path d=\"{d}\" fill=\"{}\" fill-opacity=\"{:.2}\" fill-rule=\"{rule}\"/>",
                slice.fill.to_hex(),
                slice.fill.a,
            );
        }
    }

    for eye in &frame.eyes {
        match eye {
            ProjectedEye::Filled {
                polygon,
                fill,
                catchlight,
            } => {
                let d = loops_to_svg_path(std::slice::from_ref(polygon));
                if !d.is_empty() {
                    let _ = write!(
                        svg,
                        "<path d=\"{d}\" fill=\"{}\" fill-opacity=\"{:.2}\"/>",
                        fill.to_hex(),
                        fill.a,
                    );
                }
                if let Some((cp, cr, col)) = catchlight {
                    let _ = write!(
                        svg,
                        "<circle cx=\"{:.1}\" cy=\"{:.1}\" r=\"{:.2}\" fill=\"{}\" fill-opacity=\"{:.2}\"/>",
                        cp[0],
                        cp[1],
                        cr,
                        col.to_hex(),
                        col.a,
                    );
                }
            }
            ProjectedEye::Stroked {
                points,
                stroke_width,
                stroke,
            } => {
                if points.len() >= 2 {
                    let d = polyline_to_svg_path(points);
                    let _ = write!(
                        svg,
                        "<path d=\"{d}\" stroke=\"{}\" stroke-opacity=\"{:.2}\" stroke-width=\"{:.2}\" stroke-linecap=\"round\" stroke-linejoin=\"round\" fill=\"none\"/>",
                        stroke.to_hex(),
                        stroke.a,
                        stroke_width,
                    );
                }
            }
        }
    }

    let offset = frame.back_ribbons.len();
    for (i, r) in frame.front_ribbons.iter().enumerate() {
        write_ribbon_svg(&mut svg, r, offset + i);
    }

    svg.push_str("</svg>");
    svg
}

fn write_ribbon_svg(svg: &mut String, r: &ProjectedRibbon, grad_idx: usize) {
    if r.points.len() < 2 {
        return;
    }
    let d = polyline_to_svg_path(&r.points);
    let _ = write!(
        svg,
        "<path d=\"{d}\" stroke=\"url(#vr{grad_idx})\" stroke-width=\"{:.2}\" stroke-linecap=\"round\" stroke-linejoin=\"round\" fill=\"none\"/>",
        r.stroke_width,
    );
}

fn polyline_to_svg_path(points: &[Pt]) -> String {
    let mut d = String::with_capacity(points.len() * 14);
    for (i, p) in points.iter().enumerate() {
        if i == 0 {
            let _ = write!(d, "M{:.1} {:.1}", p[0], p[1]);
        } else {
            let _ = write!(d, "L{:.1} {:.1}", p[0], p[1]);
        }
    }
    d
}
