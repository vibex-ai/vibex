//! True 3D sculptural primitives and analytic silhouette projectors for built-in
//! Vibex Bot presets and mascots.
//!
//! Instead of extruding a flat 2D silhouette into a slab ("cookie/pancake"), each
//! built-in Bot is represented as a genuine 3D sculptural assembly (spheres,
//! ellipsoids, capsules, tapered cones, curved tubes, hollow-rimmed cylinders,
//! rounded cubes, and faceted crystals). Every smooth primitive projects to a
//! single exact analytic 2D contour (eliminating quad-strip seams and moiré
//! cracks) and exposes an exact curved 3D [`EyeSurface`] so eyes wrap and
//! foreshorten naturally across the head during 360° drag rotation.

use std::f32::consts::{PI, TAU};

use super::path::Pt;

/// Curved 3D front surface on which a Bot's eyes rest and wrap when rotated.
#[derive(Debug, Clone, Copy)]
pub enum EyeSurface {
    /// Front hemisphere of an axis-aligned 3D ellipsoid in viewBox space.
    Ellipsoid { center: [f32; 3], radii: [f32; 3] },
    /// Front wall of a horizontal 3D cylinder/capsule (axis along X).
    CylinderX {
        center_y: f32,
        center_z: f32,
        radius: f32,
    },
    /// Front wall of a vertical 3D cylinder (axis along Y).
    CylinderY {
        center_x: f32,
        center_z: f32,
        radius: f32,
    },
    /// Flat front plane at `z` (for cubic robots and faceted crystals).
    Plane { z: f32 },
}

impl EyeSurface {
    /// Evaluates the 3D surface point `(x, y, z)` and outward unit normal for a
    /// viewBox `(x, y)` eye coordinate.
    #[inline]
    pub fn sample(&self, x: f32, y: f32) -> ([f32; 3], [f32; 3]) {
        match *self {
            Self::Ellipsoid { center, radii } => {
                let rx = radii[0].max(1.0);
                let ry = radii[1].max(1.0);
                let rz = radii[2].max(1.0);
                let mut u = (x - center[0]) / rx;
                let mut v = (y - center[1]) / ry;
                let r2 = u * u + v * v;
                if r2 > 0.94 {
                    let s = 0.94_f32.sqrt() / r2.sqrt();
                    u *= s;
                    v *= s;
                }
                let w = (1.0 - (u * u + v * v)).max(0.01).sqrt();
                let px = center[0] + u * rx;
                let py = center[1] + v * ry;
                let pz = center[2] + w * rz;

                let nx = u / rx;
                let ny = v / ry;
                let nz = w / rz;
                let inv = 1.0 / (nx * nx + ny * ny + nz * nz).sqrt().max(1e-5);
                ([px, py, pz], [nx * inv, ny * inv, nz * inv])
            }
            Self::CylinderX {
                center_y,
                center_z,
                radius,
            } => {
                let r = radius.max(1.0);
                let v = ((y - center_y) / r).clamp(-0.94, 0.94);
                let w = (1.0 - v * v).max(0.01).sqrt();
                ([x, center_y + v * r, center_z + w * r], [0.0, v, w])
            }
            Self::CylinderY {
                center_x,
                center_z,
                radius,
            } => {
                let r = radius.max(1.0);
                let u = ((x - center_x) / r).clamp(-0.94, 0.94);
                let w = (1.0 - u * u).max(0.01).sqrt();
                ([center_x + u * r, y, center_z + w * r], [u, 0.0, w])
            }
            Self::Plane { z } => ([x, y, z], [0.0, 0.0, 1.0]),
        }
    }
}

/// Optional recessed opening drawn inside the top rim of a hollow cylinder (e.g. Mug or Crown).
#[derive(Debug, Clone, Copy)]
pub enum HollowFill {
    /// Warm dark coffee / recessed mug interior.
    Coffee,
    /// Deep self-colored interior shadow (e.g. inside a 3D crown ring).
    DarkBody,
}

/// Single analytic 3D sculptural primitive in viewBox space (`x, y in 0..100`, `z = 0` midplane).
#[derive(Debug, Clone)]
pub enum SculptPart {
    /// Smooth 3D ellipsoid (or sphere when `radii` are equal), optionally rotated in local space.
    Ellipsoid {
        center: [f32; 3],
        radii: [f32; 3],
        /// Local orientation `[yaw, pitch, roll]` in radians.
        rot: [f32; 3],
    },
    /// Smooth 3D tapered capsule (convex hull of two 3D spheres: cylinder/cone with rounded ends).
    TaperedCapsule {
        a: [f32; 3],
        ra: f32,
        b: [f32; 3],
        rb: f32,
    },
    /// Smooth 3D curved tube defined by centerline control points `(pos, radius)`.
    Tube { nodes: Vec<([f32; 3], f32)> },
    /// True 3D cylinder or frustum from bottom center `a` to top center `b`, with optional hollow top.
    Cylinder {
        a: [f32; 3],
        b: [f32; 3],
        ra: f32,
        rb: f32,
        hollow_top: Option<(f32, HollowFill)>,
    },
    /// True 3D rounded cube/box (Minkowski sum of inner box `[-half, +half]` with sphere `radius`).
    RoundedBox {
        center: [f32; 3],
        half: [f32; 3],
        radius: f32,
    },
    /// True 3D faceted octagonal double-ended crystal mesh.
    FacetedCrystal {
        center: [f32; 3],
        radius: f32,
        waist_half_h: f32,
        tip_half_h: f32,
    },
}

/// Complete true-3D volumetric sculpture definition for a Bot preset or mascot.
#[derive(Debug, Clone)]
pub struct AvatarSculpture {
    /// Rotation pivot `(x, y)` in viewBox space.
    pub pivot: Pt,
    /// Approximate bounding radius in viewBox units (used for studio gradient scale & depth shading).
    pub radius_hint: f32,
    /// Curved 3D front surface on which the Bot's eyes sit and foreshorten.
    pub eye_surface: EyeSurface,
    /// Constituent 3D primitives assembled into the figurine.
    pub parts: Vec<SculptPart>,
}

/// Returns the true 3D sculptural model for any built-in gallery preset or mascot species ID.
///
/// Custom user-imported SVG silhouettes return `None` and fall back to smooth
/// distance-field pillow inflation in the renderer.
pub fn sculpture_for_id(id: &str) -> Option<AvatarSculpture> {
    match id {
        // 1. Orb (圆宝) — true 3D sphere from every angle
        "preset-orb" => Some(AvatarSculpture {
            pivot: [50.0, 50.0],
            radius_hint: 36.0,
            eye_surface: EyeSurface::Ellipsoid {
                center: [50.0, 50.0, 0.0],
                radii: [36.0, 36.0, 36.0],
            },
            parts: vec![SculptPart::Ellipsoid {
                center: [50.0, 50.0, 0.0],
                radii: [36.0, 36.0, 36.0],
                rot: [0.0, 0.0, 0.0],
            }],
        }),

        // 2. Capsule (胶囊) — true 3D horizontal pill (circular when viewed from the side)
        "preset-capsule" => Some(AvatarSculpture {
            pivot: [50.0, 50.0],
            radius_hint: 38.0,
            eye_surface: EyeSurface::CylinderX {
                center_y: 50.0,
                center_z: 0.0,
                radius: 26.0,
            },
            parts: vec![SculptPart::TaperedCapsule {
                a: [36.0, 50.0, 0.0],
                ra: 26.0,
                b: [64.0, 50.0, 0.0],
                rb: 26.0,
            }],
        }),

        // 3. Kitty (小猫) — plump 3D sitting cat with spherical head, 3D ears, ovoid torso & curled tail
        "preset-kitty" => Some(AvatarSculpture {
            pivot: [48.0, 52.0],
            radius_hint: 37.0,
            eye_surface: EyeSurface::Ellipsoid {
                center: [46.0, 44.0, 2.0],
                radii: [29.0, 24.5, 27.5],
            },
            parts: vec![
                // Plump 3D rounded head
                SculptPart::Ellipsoid {
                    center: [46.0, 44.0, 2.0],
                    radii: [29.0, 24.5, 27.5],
                    rot: [0.0, 0.0, 0.0],
                },
                // Pointed-round 3D left & right cat ears perched on the head crown
                SculptPart::TaperedCapsule {
                    a: [28.0, 29.0, 1.5],
                    ra: 10.5,
                    b: [21.5, 13.0, 2.5],
                    rb: 4.5,
                },
                SculptPart::TaperedCapsule {
                    a: [64.0, 29.0, 1.5],
                    ra: 10.5,
                    b: [70.5, 13.0, 2.5],
                    rb: 4.5,
                },
                // Plump sitting 3D ovoid torso tucked neatly beneath the head
                SculptPart::Ellipsoid {
                    center: [46.0, 69.5, -2.5],
                    radii: [23.5, 20.5, 22.5],
                    rot: [0.0, 0.0, 0.0],
                },
                // Curled 3D tubular tail wrapping around the back-right
                SculptPart::Tube {
                    nodes: vec![
                        ([58.0, 79.0, -12.0], 6.8),
                        ([73.0, 77.5, -10.5], 5.8),
                        ([83.0, 69.5, -6.0], 5.0),
                        ([84.5, 57.5, -1.5], 4.6),
                    ],
                },
            ],
        }),

        // 4. Puppy (小狗) — plump 3D sitting puppy with floppy 3D ears, soft muzzle & wagging tail
        "preset-puppy" => Some(AvatarSculpture {
            pivot: [48.0, 52.0],
            radius_hint: 37.0,
            eye_surface: EyeSurface::Ellipsoid {
                center: [46.0, 42.0, 2.0],
                radii: [26.5, 23.5, 25.5],
            },
            parts: vec![
                // Rounded 3D puppy head
                SculptPart::Ellipsoid {
                    center: [46.0, 42.0, 2.0],
                    radii: [26.5, 23.5, 25.5],
                    rot: [0.0, 0.0, 0.0],
                },
                // Soft rounded lower cheek/muzzle fullness
                SculptPart::Ellipsoid {
                    center: [46.0, 51.0, 12.0],
                    radii: [18.5, 13.5, 15.0],
                    rot: [0.0, 0.0, 0.0],
                },
                // Droopy floppy 3D ears hanging down the sides
                SculptPart::TaperedCapsule {
                    a: [22.0, 34.0, 3.0],
                    ra: 9.2,
                    b: [14.0, 54.0, 6.5],
                    rb: 7.0,
                },
                SculptPart::TaperedCapsule {
                    a: [70.0, 34.0, 3.0],
                    ra: 9.2,
                    b: [78.0, 54.0, 6.5],
                    rb: 7.0,
                },
                // Plump sitting 3D body
                SculptPart::Ellipsoid {
                    center: [46.0, 69.5, -2.5],
                    radii: [22.5, 20.0, 21.5],
                    rot: [0.0, 0.0, 0.0],
                },
                // Perky 3D tail
                SculptPart::Tube {
                    nodes: vec![
                        ([58.0, 77.5, -12.0], 6.4),
                        ([73.0, 75.0, -10.0], 5.4),
                        ([83.5, 65.5, -5.0], 4.8),
                    ],
                },
            ],
        }),

        // 5. Cloud (云朵) — true 3D billowing cumulus sphere cluster with Z depth
        "preset-cloud" => Some(AvatarSculpture {
            pivot: [50.0, 54.0],
            radius_hint: 39.0,
            eye_surface: EyeSurface::Ellipsoid {
                center: [50.0, 55.0, 6.0],
                radii: [27.0, 23.0, 24.0],
            },
            parts: vec![
                // Lower rounded 3D pillow base
                SculptPart::TaperedCapsule {
                    a: [26.0, 63.0, 0.0],
                    ra: 17.5,
                    b: [74.0, 63.0, 0.0],
                    rb: 17.5,
                },
                // Front-center main puff (carries the face)
                SculptPart::Ellipsoid {
                    center: [50.0, 55.0, 6.0],
                    radii: [27.0, 23.0, 24.0],
                    rot: [0.0, 0.0, 0.0],
                },
                // Tall upper-left crown puff
                SculptPart::Ellipsoid {
                    center: [45.0, 36.5, 1.0],
                    radii: [20.5, 19.5, 19.5],
                    rot: [0.0, 0.0, 0.0],
                },
                // Upper-right billowing puff
                SculptPart::Ellipsoid {
                    center: [66.0, 45.5, -2.5],
                    radii: [17.5, 16.5, 17.5],
                    rot: [0.0, 0.0, 0.0],
                },
                // Left & right wing puffs
                SculptPart::Ellipsoid {
                    center: [24.0, 56.5, -2.5],
                    radii: [16.5, 16.5, 16.5],
                    rot: [0.0, 0.0, 0.0],
                },
                SculptPart::Ellipsoid {
                    center: [76.0, 61.0, 1.0],
                    radii: [16.0, 15.5, 16.0],
                    rot: [0.0, 0.0, 0.0],
                },
                // Back billowing volume so top/side views read as a fluffy 3D cloud
                SculptPart::Ellipsoid {
                    center: [50.0, 53.0, -12.0],
                    radii: [23.0, 18.5, 17.5],
                    rot: [0.0, 0.0, 0.0],
                },
            ],
        }),

        // 6. Sprout (嫩芽) — plump 3D bulb + stem + 3D twin arching leaves twisted gently in Z
        "preset-sprout" => Some(AvatarSculpture {
            pivot: [50.0, 54.0],
            radius_hint: 37.0,
            eye_surface: EyeSurface::Ellipsoid {
                center: [50.0, 61.0, 0.0],
                radii: [32.0, 27.0, 29.0],
            },
            parts: vec![
                // Plump 3D seedling bulb
                SculptPart::Ellipsoid {
                    center: [50.0, 61.0, 0.0],
                    radii: [32.0, 27.0, 29.0],
                    rot: [0.0, 0.0, 0.0],
                },
                // Short central 3D stem
                SculptPart::TaperedCapsule {
                    a: [50.0, 39.0, 0.0],
                    ra: 5.8,
                    b: [50.0, 26.5, 0.0],
                    rb: 4.8,
                },
                // Left arching 3D leaf
                SculptPart::TaperedCapsule {
                    a: [47.5, 29.0, 1.0],
                    ra: 6.2,
                    b: [28.0, 18.0, 6.0],
                    rb: 8.2,
                },
                SculptPart::TaperedCapsule {
                    a: [28.0, 18.0, 6.0],
                    ra: 7.8,
                    b: [19.5, 15.5, 7.5],
                    rb: 3.6,
                },
                // Right arching 3D leaf
                SculptPart::TaperedCapsule {
                    a: [52.5, 29.0, -1.0],
                    ra: 6.2,
                    b: [72.0, 18.0, -6.0],
                    rb: 8.2,
                },
                SculptPart::TaperedCapsule {
                    a: [72.0, 18.0, -6.0],
                    ra: 7.8,
                    b: [80.5, 15.5, -7.5],
                    rb: 3.6,
                },
            ],
        }),

        // 7. Star (星宝) — puffy plush 3D 5-point star cushion
        "preset-star" => {
            let cx = 50.0_f32;
            let cy = 53.0_f32;
            let mut parts = vec![SculptPart::Ellipsoid {
                center: [cx, cy, 0.0],
                radii: [23.5, 23.5, 21.5],
                rot: [0.0, 0.0, 0.0],
            }];
            for i in 0..5 {
                let angle = -PI * 0.5 + (i as f32) * (TAU / 5.0);
                let tip_r = 35.5_f32;
                parts.push(SculptPart::TaperedCapsule {
                    a: [cx + angle.cos() * 4.0, cy + angle.sin() * 4.0, 0.0],
                    ra: 16.5,
                    b: [cx + angle.cos() * tip_r, cy + angle.sin() * tip_r, 0.0],
                    rb: 6.6,
                });
            }
            Some(AvatarSculpture {
                pivot: [50.0, 52.0],
                radius_hint: 38.0,
                eye_surface: EyeSurface::Ellipsoid {
                    center: [50.0, 53.0, 0.0],
                    radii: [28.0, 28.0, 22.0],
                },
                parts,
            })
        }

        // 8. Cube (方方) — true 3D rounded cube buddy-bot with top antenna & side ear-pods
        "preset-cube" => Some(AvatarSculpture {
            pivot: [50.0, 54.0],
            radius_hint: 39.0,
            eye_surface: EyeSurface::Plane { z: 29.0 },
            parts: vec![
                // True 3D rounded cube (full cubic depth!)
                SculptPart::RoundedBox {
                    center: [50.0, 56.0, 0.0],
                    half: [21.5, 19.5, 19.0],
                    radius: 10.0,
                },
                // Top 3D antenna stem + bobble sphere
                SculptPart::TaperedCapsule {
                    a: [50.0, 28.0, 0.0],
                    ra: 4.2,
                    b: [50.0, 19.0, 0.0],
                    rb: 3.6,
                },
                SculptPart::Ellipsoid {
                    center: [50.0, 15.0, 0.0],
                    radii: [6.8, 6.8, 6.8],
                    rot: [0.0, 0.0, 0.0],
                },
                // Left & right cylindrical/rounded ear-pods
                SculptPart::TaperedCapsule {
                    a: [19.0, 55.0, 0.0],
                    ra: 8.5,
                    b: [14.0, 55.0, 0.0],
                    rb: 7.4,
                },
                SculptPart::TaperedCapsule {
                    a: [81.0, 55.0, 0.0],
                    ra: 8.5,
                    b: [86.0, 55.0, 0.0],
                    rb: 7.4,
                },
            ],
        }),

        // 9. Heart (甜心) — plump sculpted 3D plush heart
        "preset-heart" => Some(AvatarSculpture {
            pivot: [50.0, 51.0],
            radius_hint: 38.0,
            eye_surface: EyeSurface::Ellipsoid {
                center: [50.0, 49.0, 0.0],
                radii: [30.0, 26.0, 22.5],
            },
            parts: vec![
                // Twin plump upper 3D lobes
                SculptPart::Ellipsoid {
                    center: [33.5, 38.0, 0.0],
                    radii: [21.0, 21.0, 21.0],
                    rot: [0.0, 0.0, 0.0],
                },
                SculptPart::Ellipsoid {
                    center: [66.5, 38.0, 0.0],
                    radii: [21.0, 21.0, 21.0],
                    rot: [0.0, 0.0, 0.0],
                },
                // Center fullness
                SculptPart::Ellipsoid {
                    center: [50.0, 49.0, 0.0],
                    radii: [24.0, 20.5, 22.5],
                    rot: [0.0, 0.0, 0.0],
                },
                // Smooth tapered 3D cheeks converging to the bottom heart point
                SculptPart::TaperedCapsule {
                    a: [33.5, 42.0, 0.0],
                    ra: 19.5,
                    b: [50.0, 80.5, 0.0],
                    rb: 7.5,
                },
                SculptPart::TaperedCapsule {
                    a: [66.5, 42.0, 0.0],
                    ra: 19.5,
                    b: [50.0, 80.5, 0.0],
                    rb: 7.5,
                },
            ],
        }),

        // 10. Ghost / Sprite (小灵) — round 3D dome spirit with 360° scalloped skirt & stubby arms
        "preset-ghost" => {
            let mut parts = vec![
                // Round hemispherical 3D dome head
                SculptPart::Ellipsoid {
                    center: [50.0, 42.0, 0.0],
                    radii: [28.0, 28.0, 28.0],
                    rot: [0.0, 0.0, 0.0],
                },
                // Cylindrical 3D spirit body
                SculptPart::Cylinder {
                    a: [50.0, 72.0, 0.0],
                    b: [50.0, 42.0, 0.0],
                    ra: 28.0,
                    rb: 28.0,
                    hollow_top: None,
                },
                // Cute stubby 3D side arms angled gently forward
                SculptPart::TaperedCapsule {
                    a: [24.0, 52.0, 2.0],
                    ra: 6.4,
                    b: [14.5, 56.5, 7.5],
                    rb: 5.4,
                },
                SculptPart::TaperedCapsule {
                    a: [76.0, 52.0, 2.0],
                    ra: 6.4,
                    b: [85.5, 56.5, 7.5],
                    rb: 5.4,
                },
            ];
            // 6 rounded 3D scalloped skirt puffs arranged in a full 3D circle
            for i in 0..6 {
                let ang = (i as f32) * (TAU / 6.0);
                parts.push(SculptPart::Ellipsoid {
                    center: [50.0 + ang.cos() * 19.5, 74.0, ang.sin() * 19.5],
                    radii: [9.8, 10.5, 9.8],
                    rot: [0.0, 0.0, 0.0],
                });
            }
            Some(AvatarSculpture {
                pivot: [50.0, 50.0],
                radius_hint: 36.0,
                eye_surface: EyeSurface::CylinderY {
                    center_x: 50.0,
                    center_z: 0.0,
                    radius: 28.0,
                },
                parts,
            })
        }

        // 11. Drop (水滴) — true 3D lathe-revolved dewdrop (circular in top view!)
        "preset-drop" => Some(AvatarSculpture {
            pivot: [50.0, 53.0],
            radius_hint: 36.0,
            eye_surface: EyeSurface::Ellipsoid {
                center: [50.0, 61.0, 0.0],
                radii: [29.0, 27.0, 29.0],
            },
            parts: vec![
                SculptPart::Ellipsoid {
                    center: [50.0, 61.0, 0.0],
                    radii: [29.0, 27.0, 29.0],
                    rot: [0.0, 0.0, 0.0],
                },
                SculptPart::TaperedCapsule {
                    a: [50.0, 56.0, 0.0],
                    ra: 26.5,
                    b: [50.0, 32.0, 0.0],
                    rb: 13.8,
                },
                SculptPart::TaperedCapsule {
                    a: [50.0, 34.0, 0.0],
                    ra: 14.2,
                    b: [50.0, 14.0, 0.0],
                    rb: 3.8,
                },
            ],
        }),

        // 12. Clover (四叶) — plump 3D 4-leaf lucky charm with curved stem
        "preset-clover" => Some(AvatarSculpture {
            pivot: [50.0, 50.0],
            radius_hint: 38.0,
            eye_surface: EyeSurface::Ellipsoid {
                center: [50.0, 48.0, 0.0],
                radii: [26.0, 26.0, 18.5],
            },
            parts: vec![
                SculptPart::Ellipsoid {
                    center: [50.0, 48.0, 0.0],
                    radii: [18.5, 18.5, 17.5],
                    rot: [0.0, 0.0, 0.0],
                },
                SculptPart::TaperedCapsule {
                    a: [50.0, 48.0, 0.0],
                    ra: 15.0,
                    b: [32.5, 30.5, 3.0],
                    rb: 16.5,
                },
                SculptPart::TaperedCapsule {
                    a: [50.0, 48.0, 0.0],
                    ra: 15.0,
                    b: [67.5, 30.5, -3.0],
                    rb: 16.5,
                },
                SculptPart::TaperedCapsule {
                    a: [50.0, 48.0, 0.0],
                    ra: 15.0,
                    b: [32.5, 65.5, -3.0],
                    rb: 16.5,
                },
                SculptPart::TaperedCapsule {
                    a: [50.0, 48.0, 0.0],
                    ra: 15.0,
                    b: [67.5, 65.5, 3.0],
                    rb: 16.5,
                },
                SculptPart::Tube {
                    nodes: vec![
                        ([50.0, 66.0, -1.0], 4.2),
                        ([51.0, 79.0, -2.0], 3.6),
                        ([57.0, 87.5, -1.0], 3.2),
                    ],
                },
            ],
        }),

        // 13. Crown (皇冠) — true 3D circular royal crown ring with 5 pearl-topped peaks
        "preset-crown" => {
            let mut parts = vec![
                // Circular flared 3D crown band with hollow center when tilted to top view
                SculptPart::Cylinder {
                    a: [50.0, 79.0, 0.0],
                    b: [50.0, 46.0, 0.0],
                    ra: 28.5,
                    rb: 32.5,
                    hollow_top: Some((0.72, HollowFill::DarkBody)),
                },
                // Plump rolled base cushion ring
                SculptPart::Ellipsoid {
                    center: [50.0, 77.0, 0.0],
                    radii: [31.5, 8.2, 31.5],
                    rot: [0.0, 0.0, 0.0],
                },
            ];
            // 5 crown peaks around the 3D circular rim (front-center tallest!)
            let peak_angles: [(f32, f32, f32); 5] = [
                (0.0, 17.5, 5.4),   // Front-center royal peak
                (-1.12, 24.0, 4.8), // Left-front peak
                (1.12, 24.0, 4.8),  // Right-front peak
                (-2.38, 28.0, 4.4), // Back-left peak
                (2.38, 28.0, 4.4),  // Back-right peak
            ];
            for (ang, tip_y, pearl_r) in peak_angles {
                let rim_x = 50.0 + ang.sin() * 29.0;
                let rim_z = ang.cos() * 29.0;
                let tip_x = 50.0 + ang.sin() * 31.5;
                let tip_z = ang.cos() * 31.5;
                parts.push(SculptPart::TaperedCapsule {
                    a: [rim_x, 48.0, rim_z],
                    ra: 8.2,
                    b: [tip_x, tip_y + 3.0, tip_z],
                    rb: 3.8,
                });
                parts.push(SculptPart::Ellipsoid {
                    center: [tip_x, tip_y, tip_z],
                    radii: [pearl_r, pearl_r, pearl_r],
                    rot: [0.0, 0.0, 0.0],
                });
            }
            Some(AvatarSculpture {
                pivot: [50.0, 54.0],
                radius_hint: 37.0,
                eye_surface: EyeSurface::CylinderY {
                    center_x: 50.0,
                    center_z: 0.0,
                    radius: 30.5,
                },
                parts,
            })
        }

        // 14. Mug (咖啡杯) — true 3D cylindrical coffee cup with hollow top coffee & 3D C-handle
        "preset-mug" => Some(AvatarSculpture {
            pivot: [48.0, 55.0],
            radius_hint: 36.0,
            eye_surface: EyeSurface::CylinderY {
                center_x: 43.0,
                center_z: 0.0,
                radius: 27.5,
            },
            parts: vec![
                // Rounded bottom base cap
                SculptPart::Ellipsoid {
                    center: [43.0, 80.5, 0.0],
                    radii: [26.8, 6.5, 26.8],
                    rot: [0.0, 0.0, 0.0],
                },
                // True 3D cylindrical mug barrel with recessed coffee hollow on top!
                SculptPart::Cylinder {
                    a: [43.0, 80.5, 0.0],
                    b: [43.0, 26.5, 0.0],
                    ra: 26.8,
                    rb: 27.8,
                    hollow_top: Some((0.78, HollowFill::Coffee)),
                },
                // True 3D curved tubular mug handle (real open loop!)
                SculptPart::Tube {
                    nodes: vec![
                        ([66.5, 38.0, 0.0], 4.8),
                        ([80.0, 39.5, 0.0], 4.8),
                        ([87.0, 47.0, 0.0], 4.8),
                        ([87.0, 57.0, 0.0], 4.8),
                        ([80.0, 64.5, 0.0], 4.8),
                        ([66.5, 66.0, 0.0], 4.8),
                    ],
                },
            ],
        }),

        // 15. Crystal (晶石) — true 3D faceted octagonal double-ended crystal
        "preset-gem" => Some(AvatarSculpture {
            pivot: [50.0, 50.0],
            radius_hint: 38.0,
            eye_surface: EyeSurface::Plane { z: 27.0 },
            parts: vec![SculptPart::FacetedCrystal {
                center: [50.0, 50.0, 0.0],
                radius: 29.0,
                waist_half_h: 19.0,
                tip_half_h: 40.0,
            }],
        }),

        // Built-in 6 Mascot Species — all true 3D sculpted heads/figurines
        "mascot-fox" => Some(AvatarSculpture {
            pivot: [50.0, 54.0],
            radius_hint: 37.0,
            eye_surface: EyeSurface::Ellipsoid {
                center: [50.0, 56.0, 0.0],
                radii: [34.5, 29.5, 31.0],
            },
            parts: vec![
                SculptPart::Ellipsoid {
                    center: [50.0, 56.0, 0.0],
                    radii: [34.5, 29.5, 31.0],
                    rot: [0.0, 0.0, 0.0],
                },
                SculptPart::TaperedCapsule {
                    a: [29.0, 35.0, 0.0],
                    ra: 11.5,
                    b: [21.5, 13.5, 2.0],
                    rb: 4.5,
                },
                SculptPart::TaperedCapsule {
                    a: [71.0, 35.0, 0.0],
                    ra: 11.5,
                    b: [78.5, 13.5, 2.0],
                    rb: 4.5,
                },
            ],
        }),

        "mascot-cat" => Some(AvatarSculpture {
            pivot: [50.0, 54.0],
            radius_hint: 37.0,
            eye_surface: EyeSurface::Ellipsoid {
                center: [50.0, 56.0, 0.0],
                radii: [35.5, 30.0, 32.5],
            },
            parts: vec![
                SculptPart::Ellipsoid {
                    center: [50.0, 56.0, 0.0],
                    radii: [35.5, 30.0, 32.5],
                    rot: [0.0, 0.0, 0.0],
                },
                SculptPart::TaperedCapsule {
                    a: [30.0, 34.0, 1.0],
                    ra: 11.0,
                    b: [23.5, 15.0, 2.5],
                    rb: 4.8,
                },
                SculptPart::TaperedCapsule {
                    a: [70.0, 34.0, 1.0],
                    ra: 11.0,
                    b: [76.5, 15.0, 2.5],
                    rb: 4.8,
                },
            ],
        }),

        "mascot-bear" => Some(AvatarSculpture {
            pivot: [50.0, 54.0],
            radius_hint: 37.0,
            eye_surface: EyeSurface::Ellipsoid {
                center: [50.0, 56.0, 0.0],
                radii: [35.0, 31.0, 33.0],
            },
            parts: vec![
                SculptPart::Ellipsoid {
                    center: [50.0, 56.0, 0.0],
                    radii: [35.0, 31.0, 33.0],
                    rot: [0.0, 0.0, 0.0],
                },
                SculptPart::Ellipsoid {
                    center: [22.0, 25.5, 0.0],
                    radii: [12.5, 12.5, 11.5],
                    rot: [0.0, 0.0, 0.0],
                },
                SculptPart::Ellipsoid {
                    center: [78.0, 25.5, 0.0],
                    radii: [12.5, 12.5, 11.5],
                    rot: [0.0, 0.0, 0.0],
                },
            ],
        }),

        "mascot-otter" => Some(AvatarSculpture {
            pivot: [50.0, 53.0],
            radius_hint: 38.0,
            eye_surface: EyeSurface::Ellipsoid {
                center: [50.0, 54.0, 0.0],
                radii: [37.0, 31.5, 32.0],
            },
            parts: vec![
                SculptPart::Ellipsoid {
                    center: [50.0, 54.0, 0.0],
                    radii: [37.0, 31.5, 32.0],
                    rot: [0.0, 0.0, 0.0],
                },
                SculptPart::Ellipsoid {
                    center: [15.5, 43.0, -1.0],
                    radii: [8.8, 8.8, 8.0],
                    rot: [0.0, 0.0, 0.0],
                },
                SculptPart::Ellipsoid {
                    center: [84.5, 43.0, -1.0],
                    radii: [8.8, 8.8, 8.0],
                    rot: [0.0, 0.0, 0.0],
                },
            ],
        }),

        "mascot-owl" => Some(AvatarSculpture {
            pivot: [50.0, 53.0],
            radius_hint: 37.0,
            eye_surface: EyeSurface::Ellipsoid {
                center: [50.0, 54.0, 0.0],
                radii: [34.5, 33.0, 31.5],
            },
            parts: vec![
                SculptPart::Ellipsoid {
                    center: [50.0, 54.0, 0.0],
                    radii: [34.5, 33.0, 31.5],
                    rot: [0.0, 0.0, 0.0],
                },
                SculptPart::TaperedCapsule {
                    a: [30.0, 28.0, 1.0],
                    ra: 9.5,
                    b: [20.0, 15.0, 2.0],
                    rb: 4.5,
                },
                SculptPart::TaperedCapsule {
                    a: [70.0, 28.0, 1.0],
                    ra: 9.5,
                    b: [80.0, 15.0, 2.0],
                    rb: 4.5,
                },
            ],
        }),

        "mascot-robot" => Some(AvatarSculpture {
            pivot: [50.0, 53.0],
            radius_hint: 38.0,
            eye_surface: EyeSurface::Plane { z: 31.5 },
            parts: vec![
                SculptPart::RoundedBox {
                    center: [50.0, 55.0, 0.0],
                    half: [24.5, 21.0, 21.0],
                    radius: 10.5,
                },
                SculptPart::TaperedCapsule {
                    a: [50.0, 25.0, 0.0],
                    ra: 7.5,
                    b: [50.0, 17.5, 0.0],
                    rb: 6.2,
                },
            ],
        }),

        _ => None,
    }
}

/// Computes the exact 2D convex hull (Andrew's monotone chain) of a point set.
///
/// Guarantees a clean, non-self-intersecting closed polygon with zero seam gaps.
pub(crate) fn convex_hull_2d(pts: &[Pt]) -> Vec<Pt> {
    if pts.len() < 3 {
        return pts.to_vec();
    }
    let mut sorted = pts.to_vec();
    sorted.sort_by(|a, b| a[0].total_cmp(&b[0]).then_with(|| a[1].total_cmp(&b[1])));
    sorted.dedup_by(|a, b| (a[0] - b[0]).abs() < 1e-4 && (a[1] - b[1]).abs() < 1e-4);
    if sorted.len() < 3 {
        return sorted;
    }

    #[inline]
    fn cross(o: Pt, a: Pt, b: Pt) -> f32 {
        (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
    }

    let mut lower: Vec<Pt> = Vec::with_capacity(sorted.len());
    for &p in &sorted {
        while lower.len() >= 2 && cross(lower[lower.len() - 2], lower[lower.len() - 1], p) <= 0.0 {
            lower.pop();
        }
        lower.push(p);
    }

    let mut upper: Vec<Pt> = Vec::with_capacity(sorted.len());
    for &p in sorted.iter().rev() {
        while upper.len() >= 2 && cross(upper[upper.len() - 2], upper[upper.len() - 1], p) <= 0.0 {
            upper.pop();
        }
        upper.push(p);
    }

    lower.pop();
    upper.pop();
    lower.extend(upper);
    lower
}

/// Exact 2D silhouette of two projected circles joined by their outer common tangents.
pub(crate) fn two_circle_capsule_hull_2d(
    ca: Pt,
    ra: f32,
    cb: Pt,
    rb: f32,
    arc_steps: usize,
) -> Vec<Pt> {
    let ra = ra.max(0.5);
    let rb = rb.max(0.5);
    let dx = cb[0] - ca[0];
    let dy = cb[1] - ca[1];
    let dist = dx.hypot(dy);

    // One circle encloses the other (e.g. viewing straight down the capsule axis).
    if dist + ra.min(rb) <= ra.max(rb) + 0.08 {
        let (c, r) = if ra >= rb { (ca, ra) } else { (cb, rb) };
        let steps = (arc_steps * 2).max(24);
        let mut poly = Vec::with_capacity(steps);
        for i in 0..steps {
            let theta = (i as f32 / steps as f32) * TAU;
            poly.push([c[0] + theta.cos() * r, c[1] + theta.sin() * r]);
        }
        return poly;
    }

    let alpha = dy.atan2(dx);
    let cos_beta = ((ra - rb) / dist).clamp(-0.9995, 0.9995);
    let beta = cos_beta.acos();

    let mut poly = Vec::with_capacity((arc_steps + 1) * 2);

    // Outer arc on circle A from (alpha + beta) -> (alpha + TAU - beta)
    let a_start = alpha + beta;
    let a_sweep = TAU - 2.0 * beta;
    for i in 0..=arc_steps {
        let theta = a_start + (i as f32 / arc_steps as f32) * a_sweep;
        poly.push([ca[0] + theta.cos() * ra, ca[1] + theta.sin() * ra]);
    }

    // Outer arc on circle B from (alpha - beta) -> (alpha + beta)
    let b_start = alpha - beta;
    let b_sweep = 2.0 * beta;
    for i in 0..=arc_steps {
        let theta = b_start + (i as f32 / arc_steps as f32) * b_sweep;
        poly.push([cb[0] + theta.cos() * rb, cb[1] + theta.sin() * rb]);
    }

    poly
}

/// Computes an orthonormal basis `(e1, e2)` perpendicular to a unit 3D axis `u`.
#[inline]
pub(crate) fn orthonormal_basis(u: [f32; 3]) -> ([f32; 3], [f32; 3]) {
    let helper = if u[1].abs() < 0.85 {
        [0.0, 1.0, 0.0]
    } else {
        [1.0, 0.0, 0.0]
    };
    let e1 = normalize3(cross3(u, helper));
    let e2 = normalize3(cross3(u, e1));
    (e1, e2)
}

#[inline]
pub(crate) fn cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[inline]
pub(crate) fn normalize3(v: [f32; 3]) -> [f32; 3] {
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if len > 1e-5 {
        [v[0] / len, v[1] / len, v[2] / len]
    } else {
        [0.0, 0.0, 1.0]
    }
}
