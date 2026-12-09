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
use super::sculpture::{
    AvatarSculpture, HollowFill, SculptPart, convex_hull_2d, cross3, normalize3, orthonormal_basis,
    two_circle_capsule_hull_2d,
};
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
    /// Front convex face shade.
    pub body_front: AvatarRgba,
    /// Soft front-crown specular tint.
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

        // Obsidian and Slate need brighter bevel lift in dark mode so their 3D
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

        let ribbon_bands = [
            (accent.mix(white, 0.35), tile.mix(accent, 0.4)),
            (white.mix(accent, 0.45), accent),
            (tile.mix(white, 0.22), accent.mix(white, 0.5)),
        ];

        let badge_bg = if dark {
            tile.mix(AvatarRgba::rgb(18, 22, 30), 0.76)
        } else {
            tile.mix(AvatarRgba::rgb(246, 248, 252), 0.84)
        };
        let badge_border = if dark {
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

/// Smooth studio radial lighting gradient for a volumetric cap slice.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SliceRadialGradient {
    /// Highlight focal center in `0..100` viewBox space.
    pub center: Pt,
    /// Outer falloff radius in `0..100` viewBox space.
    pub radius: f32,
    /// Soft key-light highlight at the focal center (0%).
    pub inner_color: AvatarRgba,
    /// Signature body midtone (~56%).
    pub mid_color: AvatarRgba,
    /// Soft volumetric roll-off toward the shaded edge (100%).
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
}

/// Normalized camera-space studio key light (upper-left-front).
const STUDIO_KEY_LIGHT: [f32; 3] = [-0.365, -0.515, 0.775];
/// Normalized camera-space warm bounce fill light (lower-right rim).
const STUDIO_FILL_LIGHT: [f32; 3] = [0.52, 0.62, 0.58];

/// Evaluates soft clay/vinyl 3D half-Lambert + rim bounce lighting for a world-space unit normal.
#[inline]
fn shade_surface_3d(
    normal_world: [f32; 3],
    palette: AvatarRenderPalette,
    alpha: f32,
) -> AvatarRgba {
    let ndotl = (normal_world[0] * STUDIO_KEY_LIGHT[0]
        + normal_world[1] * STUDIO_KEY_LIGHT[1]
        + normal_world[2] * STUDIO_KEY_LIGHT[2])
        .clamp(-1.0, 1.0);
    let wrap = (ndotl * 0.5 + 0.5).clamp(0.0, 1.0);
    let diffuse = wrap.powf(1.26);

    let fill_dot = (normal_world[0] * STUDIO_FILL_LIGHT[0]
        + normal_world[1] * STUDIO_FILL_LIGHT[1]
        + normal_world[2] * STUDIO_FILL_LIGHT[2])
        .max(0.0);
    let fresnel = (1.0 - normal_world[2].abs()).powf(1.8);

    let t = (diffuse * 0.88 + fill_dot * fresnel * 0.16).clamp(0.0, 1.0);
    let col = if t < 0.44 {
        palette.body_back.mix(palette.body_mid, t / 0.44)
    } else if t < 0.84 {
        palette.body_mid.mix(palette.body_front, (t - 0.44) / 0.40)
    } else {
        palette
            .body_front
            .mix(palette.body_crown, (t - 0.84) / 0.16)
    };
    col.with_alpha(alpha)
}

/// Pads a 2D projected polygon outward by `pad` viewBox units from its centroid to seal
/// anti-aliasing hairline seams between adjacent crystal facets.
#[inline]
fn pad_poly_2d(pts: &[Pt], pad: f32) -> Vec<Pt> {
    if pts.is_empty() {
        return Vec::new();
    }
    let inv_n = 1.0 / pts.len() as f32;
    let cx = pts.iter().map(|p| p[0]).sum::<f32>() * inv_n;
    let cy = pts.iter().map(|p| p[1]).sum::<f32>() * inv_n;
    let mut out = Vec::with_capacity(pts.len());
    for &p in pts {
        let dx = p[0] - cx;
        let dy = p[1] - cy;
        let len = dx.hypot(dy);
        if len > 1e-4 {
            out.push([p[0] + (dx / len) * pad, p[1] + (dy / len) * pad]);
        } else {
            out.push(p);
        }
    }
    out
}

/// Subtle perspective projection from 3D pivot-centered coordinates to `0..100` viewBox,
/// returning `(screen_pt, camera_z, perspective_scale)`.
#[inline]
fn project_point_with_persp(
    p: [f32; 3],
    rot: &Rot3,
    pivot: Pt,
    scale_x: f32,
    scale_y: f32,
    offset_x: f32,
    offset_y: f32,
    body_scale: f32,
) -> (Pt, f32, f32) {
    let r = rot.apply([p[0] * scale_x, p[1] * scale_y, p[2]]);
    let focal = 260.0_f32;
    let persp = (focal / (focal - r[2])).clamp(0.75, 1.35) * body_scale;
    let sx = pivot[0] + r[0] * persp + offset_x;
    let sy = pivot[1] + r[1] * persp + offset_y;
    ([sx, sy], r[2], persp)
}

/// Subtle perspective projection from 3D pivot-centered coordinates to `0..100` viewBox.
#[inline]
fn project_point(
    p: [f32; 3],
    rot: &Rot3,
    pivot: Pt,
    scale_x: f32,
    scale_y: f32,
    offset_x: f32,
    offset_y: f32,
    body_scale: f32,
) -> (Pt, f32) {
    let (pt, z, _) = project_point_with_persp(
        p, rot, pivot, scale_x, scale_y, offset_x, offset_y, body_scale,
    );
    (pt, z)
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

    let pivot = [50.0, 50.0];
    let rot = Rot3::from_euler(pose.yaw, pose.pitch, pose.roll);

    // 1. Project true 3D body volume when visible.
    if pose.body_presence > 0.03 {
        let body_scale = 0.84 * (0.35 + 0.65 * pose.body_presence);
        let alpha = pose.body_presence.clamp(0.0, 1.0);

        if let Some(sculpt) = &volume.sculpture {
            project_sculpture(
                sculpt,
                pose,
                &rot,
                pivot,
                body_scale,
                palette,
                alpha,
                &mut slices,
            );
            project_eyes(
                volume,
                Some(sculpt),
                pose,
                &rot,
                pivot,
                body_scale,
                palette,
                alpha,
                &mut eyes,
            );
        } else {
            project_custom_pillow(
                volume,
                pose,
                &rot,
                pivot,
                body_scale,
                palette,
                alpha,
                &mut slices,
            );
            let front_normal = rot.apply([0.0, 0.0, 1.0]);
            if front_normal[2] > 0.22 {
                let eye_alpha = (((front_normal[2] - 0.22) / 0.35).clamp(0.0, 1.0)) * alpha;
                project_eyes(
                    volume, None, pose, &rot, pivot, body_scale, palette, eye_alpha, &mut eyes,
                );
            }
        }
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

    // Sort all volumetric slices back-to-front by camera-space Z.
    slices.sort_by(|a, b| a.depth_z.total_cmp(&b.depth_z));

    // 3. Project orbiting ribbons into back (z < 0) and front (z >= 0) passes.
    for ribbon in &pose.ribbons {
        if ribbon.opacity <= 0.02 {
            continue;
        }
        project_orbit_ribbon(
            ribbon,
            pivot,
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

/// Projects a true-3D sculptural assembly using exact analytic 2D silhouette contours
/// (zero quad strips, zero AA seams) and cohesive studio vinyl lighting.
#[allow(clippy::too_many_arguments)]
fn project_sculpture(
    sculpt: &AvatarSculpture,
    pose: &AvatarPose,
    rot: &Rot3,
    pivot: Pt,
    body_scale: f32,
    palette: AvatarRenderPalette,
    alpha: f32,
    slices: &mut Vec<ProjectedSlice>,
) {
    let spivot = sculpt.pivot;
    let avg_xy = 0.5 * (pose.scale_x + pose.scale_y);

    let project_local = |p: [f32; 3]| -> (Pt, f32, f32) {
        project_point_with_persp(
            [p[0] - spivot[0], p[1] - spivot[1], p[2]],
            rot,
            pivot,
            pose.scale_x,
            pose.scale_y,
            pose.offset_x,
            pose.offset_y,
            body_scale,
        )
    };

    let (proj_pivot, pivot_z, _) = project_local([spivot[0], spivot[1], 0.0]);
    let screen_rad = (sculpt.radius_hint * body_scale * avg_xy).max(14.0);
    let hl_center = [
        proj_pivot[0] - 0.26 * screen_rad,
        proj_pivot[1] - 0.30 * screen_rad,
    ];
    let grad_radius = screen_rad * 1.28;

    let base_inner = palette.body_front.mix(palette.body_crown, 0.34);
    let base_mid = palette.body_front;
    let base_outer = palette.body_mid.mix(palette.body_front, 0.28);

    // Unified screen-space studio gradient fuses connected near primitives seamlessly
    // while gently darkening parts tucked genuinely behind the body for 3D depth separation.
    let smooth_part_style = |part_z: f32| -> (AvatarRgba, SliceRadialGradient) {
        let rel_z = (part_z - pivot_z) / (sculpt.radius_hint * body_scale).max(10.0);
        if rel_z >= -0.08 {
            (
                palette.body_front.with_alpha(alpha),
                SliceRadialGradient {
                    center: hl_center,
                    radius: grad_radius,
                    inner_color: base_inner.with_alpha(alpha),
                    mid_color: base_mid.with_alpha(alpha),
                    outer_color: base_outer.with_alpha(alpha),
                },
            )
        } else {
            let depth_shade = ((-rel_z - 0.08) * 0.42).clamp(0.0, 0.38);
            let inner = base_inner.mix(palette.body_mid, depth_shade * 0.9);
            let mid = base_mid.mix(palette.body_mid, depth_shade);
            let outer = base_outer.mix(palette.body_back, depth_shade * 1.05);
            (
                mid.with_alpha(alpha),
                SliceRadialGradient {
                    center: hl_center,
                    radius: grad_radius,
                    inner_color: inner.with_alpha(alpha),
                    mid_color: mid.with_alpha(alpha),
                    outer_color: outer.with_alpha(alpha),
                },
            )
        }
    };

    for part in &sculpt.parts {
        match part {
            SculptPart::Ellipsoid {
                center,
                radii,
                rot: local_euler,
            } => {
                let (c2d, cz, persp) = project_local(*center);
                let lrot = Rot3::from_euler(local_euler[0], local_euler[1], local_euler[2]);

                // Linear map M = R_view * diag(scale_x, scale_y, 1) * R_local * diag(rx, ry, rz)
                let mut m = [[0.0_f32; 3]; 2];
                for col in 0..3 {
                    let v = [
                        lrot.m[0][col] * radii[col] * pose.scale_x,
                        lrot.m[1][col] * radii[col] * pose.scale_y,
                        lrot.m[2][col] * radii[col],
                    ];
                    let r = rot.apply(v);
                    m[0][col] = r[0];
                    m[1][col] = r[1];
                }

                // Exact 2D projected silhouette ellipse via 2x2 covariance A = M_{2x3} * M_{2x3}^T.
                let c00 = m[0][0] * m[0][0] + m[0][1] * m[0][1] + m[0][2] * m[0][2];
                let c11 = m[1][0] * m[1][0] + m[1][1] * m[1][1] + m[1][2] * m[1][2];
                let c01 = m[0][0] * m[1][0] + m[0][1] * m[1][1] + m[0][2] * m[1][2];

                let tr = c00 + c11;
                let diff = c00 - c11;
                let disc = (diff * diff + 4.0 * c01 * c01).sqrt();
                let r1 = (0.5 * (tr + disc)).max(1e-4).sqrt() * persp;
                let r2 = (0.5 * (tr - disc)).max(1e-4).sqrt() * persp;
                let theta = 0.5 * (2.0 * c01).atan2(diff);
                let (st, ct) = theta.sin_cos();

                let steps = 36_usize;
                let mut poly = Vec::with_capacity(steps);
                for i in 0..steps {
                    let ang = (i as f32 / steps as f32) * std::f32::consts::TAU;
                    let ex = ang.cos() * r1;
                    let ey = ang.sin() * r2;
                    poly.push([c2d[0] + ex * ct - ey * st, c2d[1] + ex * st + ey * ct]);
                }

                let (fill, grad) = smooth_part_style(cz);
                slices.push(ProjectedSlice {
                    depth_z: cz,
                    fill,
                    gradient: Some(grad),
                    fill_rule: SliceFillRule::NonZero,
                    loops: vec![poly],
                });
            }

            SculptPart::TaperedCapsule { a, ra, b, rb } => {
                let (ca, za, pa) = project_local(*a);
                let (cb, zb, pb) = project_local(*b);
                let poly =
                    two_circle_capsule_hull_2d(ca, *ra * pa * avg_xy, cb, *rb * pb * avg_xy, 16);
                let mid_z = 0.5 * (za + zb);
                let (fill, grad) = smooth_part_style(mid_z);
                slices.push(ProjectedSlice {
                    depth_z: mid_z,
                    fill,
                    gradient: Some(grad),
                    fill_rule: SliceFillRule::NonZero,
                    loops: vec![poly],
                });
            }

            SculptPart::Tube { nodes } => {
                for seg in nodes.windows(2) {
                    let (a, ra) = seg[0];
                    let (b, rb) = seg[1];
                    let (ca, za, pa) = project_local(a);
                    let (cb, zb, pb) = project_local(b);
                    let poly =
                        two_circle_capsule_hull_2d(ca, ra * pa * avg_xy, cb, rb * pb * avg_xy, 12);
                    let mid_z = 0.5 * (za + zb);
                    let (fill, grad) = smooth_part_style(mid_z);
                    slices.push(ProjectedSlice {
                        depth_z: mid_z,
                        fill,
                        gradient: Some(grad),
                        fill_rule: SliceFillRule::NonZero,
                        loops: vec![poly],
                    });
                }
            }

            SculptPart::Cylinder {
                a,
                b,
                ra,
                rb,
                hollow_top,
            } => {
                let axis = normalize3([b[0] - a[0], b[1] - a[1], b[2] - a[2]]);
                let (e1, e2) = orthonormal_basis(axis);
                let steps = 32_usize;
                let mut hull_pts = Vec::with_capacity(steps * 2);
                let mut top_rim = Vec::with_capacity(steps);

                for i in 0..steps {
                    let ang = (i as f32 / steps as f32) * std::f32::consts::TAU;
                    let (sa, ca) = ang.sin_cos();
                    let dir = [
                        e1[0] * ca + e2[0] * sa,
                        e1[1] * ca + e2[1] * sa,
                        e1[2] * ca + e2[2] * sa,
                    ];
                    let pa = [
                        a[0] + dir[0] * *ra,
                        a[1] + dir[1] * *ra,
                        a[2] + dir[2] * *ra,
                    ];
                    let pb = [
                        b[0] + dir[0] * *rb,
                        b[1] + dir[1] * *rb,
                        b[2] + dir[2] * *rb,
                    ];
                    hull_pts.push(project_local(pa).0);
                    let p_top = project_local(pb).0;
                    hull_pts.push(p_top);
                    top_rim.push(p_top);
                }

                let mid = [
                    0.5 * (a[0] + b[0]),
                    0.5 * (a[1] + b[1]),
                    0.5 * (a[2] + b[2]),
                ];
                let (_, mid_z, _) = project_local(mid);
                let outer_poly = convex_hull_2d(&hull_pts);
                let (fill, grad) = smooth_part_style(mid_z);
                slices.push(ProjectedSlice {
                    depth_z: mid_z,
                    fill,
                    gradient: Some(grad),
                    fill_rule: SliceFillRule::NonZero,
                    loops: vec![outer_poly],
                });

                if let Some((inner_ratio, hollow_fill)) = hollow_top {
                    let u_world = rot.apply(axis);
                    if u_world[2] > 0.06 {
                        let rim_vis = ((u_world[2] - 0.06) / 0.16).clamp(0.0, 1.0);
                        let (top_c2d, top_z, top_persp) = project_local(*b);

                        // Subtle porcelain top-rim lip highlight.
                        let rim_col = palette
                            .body_front
                            .mix(palette.body_crown, 0.24)
                            .with_alpha(alpha * 0.90 * rim_vis);
                        slices.push(ProjectedSlice {
                            depth_z: top_z,
                            fill: rim_col,
                            gradient: None,
                            fill_rule: SliceFillRule::NonZero,
                            loops: vec![top_rim],
                        });

                        // Recessed hollow interior (coffee or crown cavity).
                        let recess = ra.min(*rb) * 0.04;
                        let r_in = *rb * inner_ratio.clamp(0.3, 0.92);
                        let mut inner_pts = Vec::with_capacity(steps);
                        for i in 0..steps {
                            let ang = (i as f32 / steps as f32) * std::f32::consts::TAU;
                            let (sa, ca) = ang.sin_cos();
                            let dir = [
                                e1[0] * ca + e2[0] * sa,
                                e1[1] * ca + e2[1] * sa,
                                e1[2] * ca + e2[2] * sa,
                            ];
                            let pin = [
                                b[0] - axis[0] * recess + dir[0] * r_in,
                                b[1] - axis[1] * recess + dir[1] * r_in,
                                b[2] - axis[2] * recess + dir[2] * r_in,
                            ];
                            inner_pts.push(project_local(pin).0);
                        }

                        let inner_r2d = (r_in * top_persp * avg_xy).max(4.0);
                        let (inner_fill, inner_grad) = match hollow_fill {
                            HollowFill::Coffee => {
                                let deep = palette
                                    .body_back
                                    .mix(AvatarRgba::rgb(22, 13, 9), 0.72)
                                    .with_alpha(alpha * rim_vis);
                                let mid_c = palette
                                    .body_back
                                    .mix(AvatarRgba::rgb(52, 31, 18), 0.64)
                                    .with_alpha(alpha * rim_vis);
                                let warm = palette
                                    .body_mid
                                    .mix(AvatarRgba::rgb(82, 50, 30), 0.60)
                                    .with_alpha(alpha * rim_vis);
                                (
                                    mid_c,
                                    Some(SliceRadialGradient {
                                        center: [
                                            top_c2d[0] + inner_r2d * 0.18,
                                            top_c2d[1] + inner_r2d * 0.16,
                                        ],
                                        radius: inner_r2d * 1.15,
                                        inner_color: warm,
                                        mid_color: mid_c,
                                        outer_color: deep,
                                    }),
                                )
                            }
                            HollowFill::DarkBody => {
                                let cavity = palette
                                    .body_back
                                    .mix(AvatarRgba::rgb(10, 14, 22), 0.36)
                                    .with_alpha(alpha * rim_vis);
                                (cavity, None)
                            }
                        };

                        slices.push(ProjectedSlice {
                            depth_z: top_z + 0.05,
                            fill: inner_fill,
                            gradient: inner_grad,
                            fill_rule: SliceFillRule::NonZero,
                            loops: vec![inner_pts],
                        });
                    }
                }
            }

            SculptPart::RoundedBox {
                center,
                half: [hx, hy, hz],
                radius,
            } => {
                let (_, cz, _) = project_local(*center);
                let corner_steps = 12_usize;
                let mut hull_pts = Vec::with_capacity(8 * corner_steps);

                for sx in [-1.0_f32, 1.0] {
                    for sy in [-1.0_f32, 1.0] {
                        for sz in [-1.0_f32, 1.0] {
                            let corner = [
                                center[0] + sx * *hx,
                                center[1] + sy * *hy,
                                center[2] + sz * *hz,
                            ];
                            let (c2d, _, persp) = project_local(corner);
                            let cr = (*radius * persp * avg_xy).max(0.5);
                            for k in 0..corner_steps {
                                let ang = (k as f32 / corner_steps as f32) * std::f32::consts::TAU;
                                hull_pts.push([c2d[0] + ang.cos() * cr, c2d[1] + ang.sin() * cr]);
                            }
                        }
                    }
                }

                let outer_poly = convex_hull_2d(&hull_pts);
                let (fill, grad) = smooth_part_style(cz);
                slices.push(ProjectedSlice {
                    depth_z: cz,
                    fill,
                    gradient: Some(grad),
                    fill_rule: SliceFillRule::NonZero,
                    loops: vec![outer_poly],
                });

                // Subtle rounded-plane shading on turned non-front cube faces so 3D planes read crisply.
                let faces: [([f32; 3], [f32; 3], [f32; 3], f32, f32, f32); 5] = [
                    // (normal, u_axis, v_axis, dist, hu, hv)
                    (
                        [0.0, -1.0, 0.0],
                        [1.0, 0.0, 0.0],
                        [0.0, 0.0, 1.0],
                        *hy,
                        *hx,
                        *hz,
                    ), // top
                    (
                        [0.0, 1.0, 0.0],
                        [1.0, 0.0, 0.0],
                        [0.0, 0.0, -1.0],
                        *hy,
                        *hx,
                        *hz,
                    ), // bottom
                    (
                        [-1.0, 0.0, 0.0],
                        [0.0, 0.0, 1.0],
                        [0.0, 1.0, 0.0],
                        *hx,
                        *hz,
                        *hy,
                    ), // left
                    (
                        [1.0, 0.0, 0.0],
                        [0.0, 0.0, -1.0],
                        [0.0, 1.0, 0.0],
                        *hx,
                        *hz,
                        *hy,
                    ), // right
                    (
                        [0.0, 0.0, -1.0],
                        [-1.0, 0.0, 0.0],
                        [0.0, 1.0, 0.0],
                        *hz,
                        *hx,
                        *hy,
                    ), // back
                ];
                let face_r = (*radius * 0.65).max(1.0);
                let corner_signs: [(f32, f32, f32); 4] = [
                    (1.0, 1.0, 0.0),
                    (-1.0, 1.0, std::f32::consts::FRAC_PI_2),
                    (-1.0, -1.0, std::f32::consts::PI),
                    (1.0, -1.0, 3.0 * std::f32::consts::FRAC_PI_2),
                ];

                for &(n, u_ax, v_ax, dist, hu, hv) in &faces {
                    let n_world = rot.apply(n);
                    if n_world[2] <= 0.18 {
                        continue;
                    }
                    let face_vis = ((n_world[2] - 0.18) / 0.36).clamp(0.0, 1.0);
                    let f_off = dist + *radius * 0.88;
                    let mut poly = Vec::with_capacity(20);
                    for &(su, sv, start_ang) in &corner_signs {
                        for step in 0..=4 {
                            let ang = start_ang + (step as f32 / 4.0) * std::f32::consts::FRAC_PI_2;
                            let cu = su * hu + ang.cos() * face_r;
                            let cv = sv * hv + ang.sin() * face_r;
                            let p3 = [
                                center[0] + n[0] * f_off + u_ax[0] * cu + v_ax[0] * cv,
                                center[1] + n[1] * f_off + u_ax[1] * cu + v_ax[1] * cv,
                                center[2] + n[2] * f_off + u_ax[2] * cu + v_ax[2] * cv,
                            ];
                            poly.push(project_local(p3).0);
                        }
                    }
                    let tint = shade_surface_3d(n_world, palette, alpha * 0.30 * face_vis);
                    slices.push(ProjectedSlice {
                        depth_z: cz + 0.12,
                        fill: tint,
                        gradient: None,
                        fill_rule: SliceFillRule::NonZero,
                        loops: vec![poly],
                    });
                }
            }

            SculptPart::FacetedCrystal {
                center,
                radius,
                waist_half_h,
                tip_half_h,
            } => {
                let top_tip = [center[0], center[1] - *tip_half_h, center[2]];
                let bot_tip = [center[0], center[1] + *tip_half_h, center[2]];
                let mut upper = [[0.0_f32; 3]; 8];
                let mut lower = [[0.0_f32; 3]; 8];
                for k in 0..8 {
                    let ang = (k as f32 + 0.5) * (std::f32::consts::TAU / 8.0);
                    let x = center[0] + ang.sin() * *radius;
                    let z = center[2] + ang.cos() * *radius;
                    upper[k] = [x, center[1] - *waist_half_h, z];
                    lower[k] = [x, center[1] + *waist_half_h, z];
                }

                let (_, center_z, _) = project_local(*center);
                let mut all_2d = Vec::with_capacity(18);
                let (top_2d, top_z, _) = project_local(top_tip);
                let (bot_2d, bot_z, _) = project_local(bot_tip);
                all_2d.push(top_2d);
                all_2d.push(bot_2d);
                let mut upper_2d = [([0.0; 2], 0.0_f32); 8];
                let mut lower_2d = [([0.0; 2], 0.0_f32); 8];
                for k in 0..8 {
                    let (pu, zu, _) = project_local(upper[k]);
                    let (pl, zl, _) = project_local(lower[k]);
                    upper_2d[k] = (pu, zu);
                    lower_2d[k] = (pl, zl);
                    all_2d.push(pu);
                    all_2d.push(pl);
                }

                // Solid silhouette backing guarantees 0% background cracks between facets.
                let backing = convex_hull_2d(&all_2d);
                slices.push(ProjectedSlice {
                    depth_z: center_z - 0.5,
                    fill: palette.body_back.with_alpha(alpha),
                    gradient: None,
                    fill_rule: SliceFillRule::NonZero,
                    loops: vec![backing],
                });

                let mut emit_facet =
                    |verts_3d: &[[f32; 3]], verts_2d: &[Pt], avg_z: f32, is_waist: bool| {
                        let e1 = [
                            verts_3d[1][0] - verts_3d[0][0],
                            verts_3d[1][1] - verts_3d[0][1],
                            verts_3d[1][2] - verts_3d[0][2],
                        ];
                        let e2 = [
                            verts_3d[2][0] - verts_3d[0][0],
                            verts_3d[2][1] - verts_3d[0][1],
                            verts_3d[2][2] - verts_3d[0][2],
                        ];
                        let mut n_local = normalize3(cross3(e1, e2));
                        let inv_len = 1.0 / verts_3d.len() as f32;
                        let fc = [
                            verts_3d.iter().map(|v| v[0]).sum::<f32>() * inv_len - center[0],
                            verts_3d.iter().map(|v| v[1]).sum::<f32>() * inv_len - center[1],
                            verts_3d.iter().map(|v| v[2]).sum::<f32>() * inv_len - center[2],
                        ];
                        if n_local[0] * fc[0] + n_local[1] * fc[1] + n_local[2] * fc[2] < 0.0 {
                            n_local = [-n_local[0], -n_local[1], -n_local[2]];
                        }

                        let n_world = rot.apply(n_local);
                        if n_world[2] <= -0.02 {
                            return;
                        }

                        let poly = pad_poly_2d(verts_2d, 0.34);
                        if is_waist && n_world[2] > 0.65 {
                            slices.push(ProjectedSlice {
                                depth_z: avg_z,
                                fill: palette.body_front.with_alpha(alpha),
                                gradient: Some(SliceRadialGradient {
                                    center: hl_center,
                                    radius: grad_radius,
                                    inner_color: base_inner.with_alpha(alpha),
                                    mid_color: base_mid.with_alpha(alpha),
                                    outer_color: base_outer.with_alpha(alpha),
                                }),
                                fill_rule: SliceFillRule::NonZero,
                                loops: vec![poly],
                            });
                        } else {
                            let fill = shade_surface_3d(n_world, palette, alpha);
                            slices.push(ProjectedSlice {
                                depth_z: avg_z,
                                fill,
                                gradient: None,
                                fill_rule: SliceFillRule::NonZero,
                                loops: vec![poly],
                            });
                        }
                    };

                for k in 0..8 {
                    let nk = (k + 1) % 8;
                    // Upper crown triangle
                    emit_facet(
                        &[top_tip, upper[k], upper[nk]],
                        &[top_2d, upper_2d[k].0, upper_2d[nk].0],
                        (top_z + upper_2d[k].1 + upper_2d[nk].1) / 3.0,
                        false,
                    );
                    // Waist rectangular facet
                    emit_facet(
                        &[upper[k], lower[k], lower[nk], upper[nk]],
                        &[upper_2d[k].0, lower_2d[k].0, lower_2d[nk].0, upper_2d[nk].0],
                        (upper_2d[k].1 + lower_2d[k].1 + lower_2d[nk].1 + upper_2d[nk].1) * 0.25,
                        true,
                    );
                    // Lower pavilion triangle
                    emit_facet(
                        &[bot_tip, lower[nk], lower[k]],
                        &[bot_2d, lower_2d[nk].0, lower_2d[k].0],
                        (bot_z + lower_2d[nk].1 + lower_2d[k].1) / 3.0,
                        false,
                    );
                }
            }
        }
    }
}

/// Seamless multi-layer inflated pillow fallback for user-imported custom 2D SVG silhouettes
/// (zero per-edge sidewall quads, zero AA cracks).
#[allow(clippy::too_many_arguments)]
fn project_custom_pillow(
    volume: &AvatarVolume,
    pose: &AvatarPose,
    rot: &Rot3,
    pivot: Pt,
    body_scale: f32,
    palette: AvatarRenderPalette,
    alpha: f32,
    slices: &mut Vec<ProjectedSlice>,
) {
    let vol_pivot = volume.pivot;
    let front_normal = rot.apply([0.0, 0.0, 1.0]);
    let front_visible = front_normal[2] >= 0.0;
    let near_normal = if front_visible {
        front_normal
    } else {
        [-front_normal[0], -front_normal[1], -front_normal[2]]
    };

    let project_local = |x: f32, y: f32, z: f32| -> (Pt, f32) {
        project_point(
            [x - vol_pivot[0], y - vol_pivot[1], z],
            rot,
            pivot,
            pose.scale_x,
            pose.scale_y,
            pose.offset_x,
            pose.offset_y,
            body_scale,
        )
    };

    // 15 smooth stacked full-contour layers form a solid, stripe-free 3D cushion at any angle.
    const LAYERS: usize = 15;
    let z_sign = if front_visible { 1.0_f32 } else { -1.0_f32 };
    let avg_scale = 0.5 * (pose.scale_x + pose.scale_y);
    let cap_rad =
        (volume.bounds.width().max(volume.bounds.height()) * 0.64 * body_scale * avg_scale)
            .max(14.0);

    for i in 0..LAYERS {
        let u = i as f32 / (LAYERS - 1) as f32; // 0 = farthest, 1 = nearest
        let z = (-1.0 + 2.0 * u) * volume.depth * z_sign;
        let is_near_cap = i + 1 == LAYERS;

        let mut projected_loops = Vec::with_capacity(volume.base_polygons.len());
        for lp in &volume.base_polygons {
            let mut proj_lp = Vec::with_capacity(lp.len());
            for &pt in lp {
                proj_lp.push(project_local(pt[0], pt[1], z).0);
            }
            projected_loops.push(proj_lp);
        }

        let (cap_center, depth_z) = project_local(vol_pivot[0], vol_pivot[1], z);
        if is_near_cap {
            let cap_ndotl = (near_normal[0] * STUDIO_KEY_LIGHT[0]
                + near_normal[1] * STUDIO_KEY_LIGHT[1]
                + near_normal[2] * STUDIO_KEY_LIGHT[2])
                .clamp(-1.0, 1.0);
            let cap_lit = (cap_ndotl * 0.5 + 0.5).clamp(0.20, 1.0);
            let hl_center = [
                cap_center[0] + (-0.28 + near_normal[0] * 0.30) * cap_rad,
                cap_center[1] + (-0.30 + near_normal[1] * 0.30) * cap_rad,
            ];
            let (base_fill, inner_col, mid_col, outer_col) = if front_visible {
                (
                    palette.body_front,
                    palette.body_front.mix(palette.body_crown, 0.34 * cap_lit),
                    palette
                        .body_mid
                        .mix(palette.body_front, 0.60 + 0.40 * cap_lit),
                    palette
                        .body_mid
                        .mix(palette.body_front, 0.16 + 0.22 * cap_lit),
                )
            } else {
                let back_base = palette.body_mid.mix(palette.body_front, 0.38);
                (
                    back_base,
                    back_base.mix(palette.body_front, 0.32 * cap_lit),
                    palette.body_mid.mix(back_base, 0.55 + 0.45 * cap_lit),
                    palette
                        .body_back
                        .mix(palette.body_mid, 0.40 + 0.25 * cap_lit),
                )
            };
            slices.push(ProjectedSlice {
                depth_z: depth_z + 0.5,
                fill: base_fill.with_alpha(alpha),
                gradient: Some(SliceRadialGradient {
                    center: hl_center,
                    radius: cap_rad * 1.18,
                    inner_color: inner_col.with_alpha(alpha),
                    mid_color: mid_col.with_alpha(alpha),
                    outer_color: outer_col.with_alpha(alpha),
                }),
                fill_rule: SliceFillRule::NonZero,
                loops: projected_loops,
            });
        } else {
            let shade = if u < 0.5 {
                palette.body_back.mix(palette.body_mid, u * 2.0)
            } else {
                palette.body_mid.mix(palette.body_front, (u - 0.5) * 1.6)
            };
            slices.push(ProjectedSlice {
                depth_z,
                fill: shade.with_alpha(alpha),
                gradient: None,
                fill_rule: SliceFillRule::NonZero,
                loops: projected_loops,
            });
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn project_eyes(
    volume: &AvatarVolume,
    sculpture: Option<&AvatarSculpture>,
    pose: &AvatarPose,
    rot: &Rot3,
    pivot: Pt,
    body_scale: f32,
    palette: AvatarRenderPalette,
    alpha: f32,
    out: &mut Vec<ProjectedEye>,
) {
    let ep = volume.eye_plane;
    let vol_pivot = sculpture.map(|s| s.pivot).unwrap_or(volume.pivot);
    let gaze_dx = pose.gaze[0].clamp(-1.0, 1.0) * ep.gaze_range[0];
    let gaze_dy = pose.gaze[1].clamp(-1.0, 1.0) * ep.gaze_range[1];
    let half_sep = ep.spacing * 0.5;
    let r_base = BASE_EYE_RADIUS * ep.scale;
    let look: EyeLook = pose.eyes;

    let project_eye_pt = |ex: f32, ey: f32, ez: f32, lx: f32, ly: f32, dz: f32| -> Pt {
        let local = if let Some(sculpt) = sculpture {
            let (surf_p, surf_n) = sculpt.eye_surface.sample(ex + lx, ey + ly);
            let lift = 0.14 + dz * 0.25;
            [
                surf_p[0] + surf_n[0] * lift - vol_pivot[0],
                surf_p[1] + surf_n[1] * lift - vol_pivot[1],
                surf_p[2] + surf_n[2] * lift,
            ]
        } else {
            [ex + lx - vol_pivot[0], ey + ly - vol_pivot[1], ez + dz]
        };
        project_point(
            local,
            rot,
            pivot,
            pose.scale_x,
            pose.scale_y,
            pose.offset_x,
            pose.offset_y,
            body_scale,
        )
        .0
    };

    for side in [-1.0_f32, 1.0_f32] {
        let ex = ep.center[0] + side * half_sep + gaze_dx;
        let ey = ep.center[1] + gaze_dy;
        let ez = ep.surface_z + (side * half_sep) * ep.slope_x * 0.25 + gaze_dy * ep.slope_y * 0.2;

        // Per-eye 3D surface-normal horizon culling on curved sculptures so each eye wraps
        // around the head rim and disappears naturally as it turns past the horizon.
        let eye_alpha = if let Some(sculpt) = sculpture {
            let (_, n_local) = sculpt.eye_surface.sample(ex, ey);
            let n_world = rot.apply(n_local);
            if n_world[2] <= 0.04 {
                continue;
            }
            (((n_world[2] - 0.04) / 0.18).clamp(0.0, 1.0)) * alpha
        } else {
            alpha
        };
        if eye_alpha <= 0.01 {
            continue;
        }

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
                poly.push(project_eye_pt(ex, ey, ez, lx, ly, 0.3));
            }
            let cp = project_eye_pt(ex, ey, ez, -r_base * 0.14 * s, -r_base * 0.14 * s, 0.5);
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
                poly.push(project_eye_pt(ex, ey, ez, lx, ly, 0.3));
            }
            let cp = project_eye_pt(ex, ey, ez, -r_base * 0.42 * s, -r_base * 0.34 * s, 0.5);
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
            let dir = -side; // left eye points right (`>`), right eye points left (`<`)
            let w = r_base * 1.08 * s;
            let h = r_base * 0.88 * s;
            // Smooth 5-point rounded chevron polyline
            let local_pts = [
                (-dir * w * 0.85, -h),
                (dir * w * 0.28, -h * 0.34),
                (dir * w * 0.78, 0.0),
                (dir * w * 0.28, h * 0.34),
                (-dir * w * 0.85, h),
            ];
            let pts = local_pts
                .into_iter()
                .map(|(lx, ly)| project_eye_pt(ex, ey, ez, lx, ly, 0.3))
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
                pts.push(project_eye_pt(ex, ey, ez, lx, ly, 0.3));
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
                let u = i as f32 / 8.0; // 0..1
                let lx = (u * 2.0 - 1.0) * width;
                let ly = arch_sign * (1.0 - (u * 2.0 - 1.0).powi(2)) * height;
                pts.push(project_eye_pt(ex, ey, ez, lx, ly, 0.3));
            }
            out.push(ProjectedEye::Stroked {
                points: pts,
                stroke_width: (r_base * 0.52 * body_scale).max(1.8),
                stroke: ink,
            });
            continue;
        }

        // 6. Continuous parametric eye supporting signature resting EyeShape
        //    (crisp stadium TallBar / BoldPill, plump RoundDot, or SoftOval), plus
        //    perk, asymmetric curiosity (`O o`), slanted brow (`\ /` vs `/ \`),
        //    flat upper lid (suspicious/drowsy), and raised lower crescent (`◠ ◠`).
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
        // Subtle vertical eyebrow-raise offset on asymmetric curious squints
        let eye_y_shift = (-asym_wide * 0.18 + asym_squint * 0.14) * r_base;

        let shape_and_project = |sx: f32, sy: f32| -> Pt {
            let ux = (sx / rx.max(1e-4)).clamp(-1.0, 1.0);
            let mut uy = (sy / ry.max(1e-4)).clamp(-1.0, 1.0);

            // `inner` is +1 toward nose bridge, -1 toward outer temple
            let inner = -side * ux;
            let brow_cut = if brow > 0.0 {
                // Focused / determined (`\ /`): press down inner top corner
                brow * (0.44 + 0.50 * inner) * 0.82
            } else {
                // Shy / puppy (`/ \`): soften and droop outer top corner
                (-brow) * (0.44 - 0.50 * inner) * 0.82
            };
            let top_limit = (-1.0 + upper_lid * 0.94 + brow_cut).clamp(-1.0, 0.42);
            if uy < top_limit {
                // Blend softly toward lid line to preserve rounded corners
                uy = top_limit + (uy - top_limit) * 0.14;
            }

            if lower_lid > 0.01 {
                // Proud / smug solid crescent (`◠ ◠`): push bottom edge upward in a smooth arch
                let arch_push = lower_lid * (0.46 + 0.62 * (1.0 - ux * ux));
                let bot_limit = (1.0 - arch_push).clamp(-0.22, 1.0);
                if uy > bot_limit {
                    uy = bot_limit;
                }
            }

            let lx = ux * rx;
            let ly = uy * ry + eye_y_shift;
            project_eye_pt(ex, ey, ez, lx, ly, 0.3)
        };

        let mut poly = Vec::with_capacity(24);
        if use_stadium {
            // Exact stadium / rounded-bar contour: straight parallel sides + semicircular caps.
            // Transitions smoothly from vertical bar (`ry >= rx`) to horizontal dash (`ry < rx`)
            // when blinking or squinting.
            let arc_steps = 10_usize;
            if ry >= rx {
                let straight = ry - rx;
                // Bottom semicircle: right (+rx, +straight) -> bottom (0, +ry) -> left (-rx, +straight)
                for i in 0..=arc_steps {
                    let theta = (i as f32 / arc_steps as f32) * std::f32::consts::PI;
                    poly.push(shape_and_project(
                        rx * theta.cos(),
                        straight + rx * theta.sin(),
                    ));
                }
                // Top semicircle: left (-rx, -straight) -> top (0, -ry) -> right (+rx, -straight)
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
                // Right semicircle: top (+straight, -ry) -> right (+rx, 0) -> bottom (+straight, +ry)
                for i in 0..=arc_steps {
                    let theta = -std::f32::consts::FRAC_PI_2
                        + (i as f32 / arc_steps as f32) * std::f32::consts::PI;
                    poly.push(shape_and_project(
                        straight + ry * theta.cos(),
                        ry * theta.sin(),
                    ));
                }
                // Left semicircle: bottom (-straight, +ry) -> left (-rx, 0) -> top (-straight, -ry)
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
                // Keep catchlight nestled inside the visible pupil area even under lowered lids/brows.
                let lid_push = (upper_lid * 0.42 + brow.abs() * 0.22).clamp(0.0, 0.52);
                let cy_frac = (-0.32 + lid_push).min(0.10);
                let cp = project_eye_pt(ex, ey, ez, -rx * 0.28, ry * cy_frac + eye_y_shift, 0.5);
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
        // Clean solid extruded rim + studio-lit 3D sphere dot.
        let back_poly = circle_polygon(cx + 0.8, cy + 1.8, r, 16);
        slices.push(ProjectedSlice {
            depth_z: 1098.0,
            fill: palette.body_back.with_alpha(opacity),
            gradient: None,
            fill_rule: SliceFillRule::NonZero,
            loops: vec![back_poly],
        });
        let front_poly = circle_polygon(cx, cy, r, 16);
        slices.push(ProjectedSlice {
            depth_z: 1102.0,
            fill: palette.body_front.with_alpha(opacity),
            gradient: Some(SliceRadialGradient {
                center: [cx - r * 0.28, cy - r * 0.30],
                radius: r * 1.45,
                inner_color: palette
                    .body_front
                    .mix(palette.body_crown, 0.42)
                    .with_alpha(opacity),
                mid_color: palette.body_front.with_alpha(opacity),
                outer_color: palette.body_mid.with_alpha(opacity),
            }),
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
    let transform = |pt: Pt, z_shift_y: f32| -> Pt {
        let dx = (pt[0] - 50.0) * scale;
        let dy = (pt[1] - 50.0) * scale;
        let rx = dx * cr - dy * sr;
        let ry = dx * sr + dy * cr;
        [50.0 + rx + shake_x, 50.0 + ry + hop_y + z_shift_y]
    };

    // Clean full-contour extruded exclamation mark (`!`) with studio-lit front face.
    let layers: [(f32, f32, AvatarRgba, bool); 3] = [
        (1096.0, 2.4, palette.body_back, false),
        (1098.0, 1.2, palette.body_mid, false),
        (1102.0, 0.0, palette.body_front, true),
    ];

    for &(z, shift_y, color, is_front) in &layers {
        let stem = rounded_capsule_polygon(50.0, 38.0, 7.6, 20.0)
            .into_iter()
            .map(|p| transform(p, shift_y))
            .collect::<Vec<_>>();
        let dot = circle_polygon(50.0, 72.0, 7.2, 16)
            .into_iter()
            .map(|p| transform(p, shift_y))
            .collect::<Vec<_>>();

        let gradient = if is_front {
            let hl = transform([43.0, 32.0], 0.0);
            Some(SliceRadialGradient {
                center: hl,
                radius: 44.0 * scale.max(0.5),
                inner_color: palette
                    .body_front
                    .mix(palette.body_crown, 0.38)
                    .with_alpha(opacity),
                mid_color: palette.body_front.with_alpha(opacity),
                outer_color: palette.body_mid.with_alpha(opacity),
            })
        } else {
            None
        };

        slices.push(ProjectedSlice {
            depth_z: z,
            fill: color.with_alpha(opacity),
            gradient,
            fill_rule: SliceFillRule::NonZero,
            loops: vec![stem, dot],
        });
    }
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

    // Split contiguous sub-runs by sign of Z so rear arcs pass cleanly behind the
    // body and front arcs sweep in front of it.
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
    // Top semicircle
    for i in 0..=8 {
        let a = std::f32::consts::PI + (i as f32 / 8.0) * std::f32::consts::PI;
        out.push([cx + a.cos() * r, (cy - straight) + a.sin() * r]);
    }
    // Bottom semicircle
    for i in 0..=8 {
        let a = (i as f32 / 8.0) * std::f32::consts::PI;
        out.push([cx + a.cos() * r, (cy + straight) + a.sin() * r]);
    }
    out
}

/// Serializes a projected [`AvatarFrame`] into standalone `0 0 100 100` SVG markup.
pub fn render_frame_svg(frame: &AvatarFrame, size_px: u32, include_badge: bool) -> String {
    let size = size_px.max(16);
    let mut svg = String::with_capacity(4096);
    let _ = write!(
        svg,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{size}\" height=\"{size}\" viewBox=\"0 0 100 100\" fill=\"none\">"
    );

    // Emit linear gradients for any projected ribbons and radial gradients for studio-lit caps.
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

    // Back ribbons
    for (idx, r) in frame.back_ribbons.iter().enumerate() {
        write_ribbon_svg(&mut svg, r, idx);
    }

    // Volumetric slices (already sorted back-to-front)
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

    // Eyes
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

    // Front ribbons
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
