//! 3D volume inference from a 2D silhouette via distance-based elliptical
//! cross-section slicing, with bounded in-memory caching for zero-allocation
//! per-frame animation.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use vibex_core::{BotSilhouetteEyes, BotSilhouetteSpec};

use super::path::{
    Bounds2D, Pt, edge_distance, extract_level_contours, is_inside_nonzero,
    parse_svg_path_to_polygons, polygons_bounds,
};
use super::spec::{BASE_EYE_RADIUS, MIN_EYE_EDGE_CLEARANCE, mascot_silhouette};

/// Default volumetric half-depth (in viewBox units) giving a plush tactile form.
pub const DEFAULT_AVATAR_DEPTH: f32 = 6.4;

/// Fill rule for a rendered slice polygon set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SliceFillRule {
    NonZero,
    EvenOdd,
}

/// Single planar cross-section slice along either the Z (front-back) or X (side) axis.
#[derive(Debug, Clone)]
pub struct VolumeSlice {
    /// Coordinate along the slice normal axis (`z` for Z-slices, `x - cx` for X-slices).
    pub coord: f32,
    /// Normalized depth weight in `0.0..=1.0` (`0` = core/midplane, `1` = outermost cap).
    pub normalized: f32,
    /// Closed polygon loops in `(x, y)` (for Z-slices) or `(y, z)` (for X-slices).
    pub loops: Vec<Vec<Pt>>,
    pub fill_rule: SliceFillRule,
}

/// Eye plane geometry inferred on the front surface of the 3D volume.
#[derive(Debug, Clone, Copy)]
pub struct EyePlane {
    /// Anchor center `(x, y)` in viewBox units.
    pub center: Pt,
    /// Horizontal center-to-center spacing between left and right eyes.
    pub spacing: f32,
    /// Safe eye scale (may gently boost small silhouettes without clipping edges).
    pub scale: f32,
    /// Front surface Z coordinate where the eyes sit.
    pub surface_z: f32,
    /// Horizontal surface slope `dz/dx` for slight 3D tilt when turning.
    pub slope_x: f32,
    /// Vertical surface slope `dz/dy`.
    pub slope_y: f32,
    /// Maximum safe gaze offset in `(dx, dy)` before approaching the outline.
    pub gaze_range: [f32; 2],
}

/// Precomputed 3D volumetric representation of a silhouette.
#[derive(Debug, Clone)]
pub struct AvatarVolume {
    pub id: String,
    pub bounds: Bounds2D,
    /// Pivot point `(cx, cy)` around which 3D rotations occur.
    pub pivot: Pt,
    /// Maximum half-thickness `max_z`.
    pub depth: f32,
    /// Base silhouette polygons at `z = 0`.
    pub base_polygons: Vec<Vec<Pt>>,
    /// Cross-section slices stacked along Z (from `-depth` to `+depth`).
    pub z_slices: Vec<VolumeSlice>,
    /// Vertical cross-section profiles stacked along X (for steep side-yaw views).
    pub x_slices: Vec<VolumeSlice>,
    /// Eye placement & front surface depth.
    pub eye_plane: EyePlane,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct VolumeCacheKey {
    body_path: String,
    eye_x_bits: u32,
    eye_y_bits: u32,
    eye_spacing_bits: u32,
    eye_scale_bits: u32,
    depth_bits: u32,
}

const MAX_CACHE_ENTRIES: usize = 48;

fn volume_cache() -> &'static Mutex<HashMap<VolumeCacheKey, Arc<AvatarVolume>>> {
    static CACHE: OnceLock<Mutex<HashMap<VolumeCacheKey, Arc<AvatarVolume>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Returns a cached (or freshly inferred) 3D volume for `spec`.
/// Falls back to the built-in Fox silhouette if `spec.body_path` fails to parse.
pub fn get_or_build_volume(spec: &BotSilhouetteSpec, depth: f32) -> Arc<AvatarVolume> {
    let clamped_depth = depth.clamp(2.0, 14.0);
    let key = VolumeCacheKey {
        body_path: spec.body_path.clone(),
        eye_x_bits: spec.eyes.x.to_bits(),
        eye_y_bits: spec.eyes.y.to_bits(),
        eye_spacing_bits: spec.eyes.spacing.to_bits(),
        eye_scale_bits: spec.eyes.scale.to_bits(),
        depth_bits: clamped_depth.to_bits(),
    };

    if let Ok(guard) = volume_cache().lock()
        && let Some(hit) = guard.get(&key)
    {
        return Arc::clone(hit);
    }

    let built = Arc::new(build_volume(spec, clamped_depth));

    if let Ok(mut guard) = volume_cache().lock() {
        if guard.len() >= MAX_CACHE_ENTRIES {
            guard.clear();
        }
        guard.insert(key, Arc::clone(&built));
    }

    built
}

/// Builds a 3D volumetric representation directly from a silhouette spec.
pub fn build_volume(spec: &BotSilhouetteSpec, depth: f32) -> AvatarVolume {
    let (resolved_spec, polygons) = match parse_svg_path_to_polygons(&spec.body_path) {
        Ok(polys) if !polys.is_empty() => (spec.clone(), polys),
        _ => {
            let fallback = mascot_silhouette(vibex_core::BotMascotSpecies::Fox);
            let polys = parse_svg_path_to_polygons(&fallback.body_path).unwrap_or_default();
            (fallback, polys)
        }
    };

    let bounds = polygons_bounds(&polygons);
    let pivot = bounds.center();

    // Sample a smooth elliptical edge-fillet height field h(x, y) inside the silhouette.
    // Using a compact 54x54 grid over the padded bounding box keeps build time < 2ms
    // while giving smooth, clean marching-squares cross-sections.
    let pad = 3.0_f32;
    let x0 = bounds.min_x - pad;
    let y0 = bounds.min_y - pad;
    let span_x = (bounds.width() + pad * 2.0).max(1.0);
    let span_y = (bounds.height() + pad * 2.0).max(1.0);
    let nx = 54_usize;
    let ny = 54_usize;
    let step_x = span_x / (nx - 1) as f32;
    let step_y = span_y / (ny - 1) as f32;

    // Fillet radius scales proportionally with silhouette size and requested depth.
    let fillet_radius = (depth * 1.65).clamp(5.0, 16.0);
    let mut field = vec![0.0_f32; nx * ny];

    for iy in 0..ny {
        let y = y0 + iy as f32 * step_y;
        for ix in 0..nx {
            let x = x0 + ix as f32 * step_x;
            if is_inside_nonzero(&polygons, x, y) {
                let d = edge_distance(&polygons, x, y);
                field[iy * nx + ix] = height_profile(d, depth, fillet_radius);
            }
        }
    }

    // Build symmetric Z cross-sections from back (-depth) to front (+depth).
    // Level 0 uses the exact original silhouette polygons with NonZero fill rule
    // so holes (e.g. Mug handle) and crisp tips stay razor-sharp.
    let positive_levels: [f32; 6] = [0.16, 0.34, 0.52, 0.69, 0.84, 0.94];
    let mut contour_levels: Vec<(f32, Vec<Vec<Pt>>)> = Vec::with_capacity(positive_levels.len());
    for &frac in &positive_levels {
        let level_z = depth * frac;
        let loops = extract_level_contours(&field, nx, ny, x0, y0, step_x, step_y, level_z);
        if !loops.is_empty() {
            contour_levels.push((frac, loops));
        }
    }

    let mut z_slices = Vec::with_capacity(contour_levels.len() * 2 + 1);
    // Back half (most negative Z first)
    for (frac, loops) in contour_levels.iter().rev() {
        z_slices.push(VolumeSlice {
            coord: -depth * *frac,
            normalized: *frac,
            loops: loops.clone(),
            fill_rule: SliceFillRule::EvenOdd,
        });
    }
    // Core silhouette midplane at z = 0
    z_slices.push(VolumeSlice {
        coord: 0.0,
        normalized: 0.0,
        loops: polygons.clone(),
        fill_rule: SliceFillRule::NonZero,
    });
    // Front half (positive Z)
    for (frac, loops) in contour_levels {
        z_slices.push(VolumeSlice {
            coord: depth * frac,
            normalized: frac,
            loops,
            fill_rule: SliceFillRule::EvenOdd,
        });
    }

    // Build X-slices (vertical cross-section profiles in the Y-Z plane) for steep yaw rotations.
    let x_slice_count = 9_usize;
    let mut x_slices = Vec::with_capacity(x_slice_count);
    let min_x = bounds.min_x + bounds.width() * 0.08;
    let max_x = bounds.max_x - bounds.width() * 0.08;
    for i in 0..x_slice_count {
        let t = if x_slice_count <= 1 {
            0.5
        } else {
            i as f32 / (x_slice_count - 1) as f32
        };
        let sx = min_x + (max_x - min_x) * t;
        let gx = ((sx - x0) / step_x).clamp(0.0, (nx - 1) as f32);
        let loops = extract_x_profile_loops(&field, nx, ny, gx, y0, step_y);
        if !loops.is_empty() {
            x_slices.push(VolumeSlice {
                coord: sx - pivot[0],
                normalized: (t - 0.5).abs() * 2.0,
                loops,
                fill_rule: SliceFillRule::EvenOdd,
            });
        }
    }

    let eye_plane = compute_eye_plane(&polygons, resolved_spec.eyes, depth, fillet_radius, &bounds);

    AvatarVolume {
        id: resolved_spec.id,
        bounds,
        pivot,
        depth,
        base_polygons: polygons,
        z_slices,
        x_slices,
        eye_plane,
    }
}

/// Elliptical dome-edge fillet profile mapping inward distance `d` -> surface height `z`.
#[inline]
fn height_profile(d: f32, depth: f32, fillet_radius: f32) -> f32 {
    if d <= 0.0 {
        return 0.0;
    }
    let u = (d / fillet_radius).clamp(0.0, 1.0);
    // Super-elliptical pillow curve: fast rise near the edge, gentle dome in the center.
    let edge_dome = (1.0 - (1.0 - u) * (1.0 - u)).sqrt();
    let subtle_crown = 0.08 * ((d - fillet_radius).max(0.0) / (fillet_radius * 2.0)).min(1.0);
    depth * (0.92 * edge_dome + subtle_crown).min(1.0)
}

/// Samples a vertical `(y, z)` profile at column `gx` and builds closed loops
/// spanning `[y, +z]` down the front and `[y, -z]` back up the rear.
fn extract_x_profile_loops(
    field: &[f32],
    nx: usize,
    ny: usize,
    gx: f32,
    y0: f32,
    step_y: f32,
) -> Vec<Vec<Pt>> {
    let ix0 = (gx.floor() as usize).min(nx - 1);
    let ix1 = (ix0 + 1).min(nx - 1);
    let frac = gx - ix0 as f32;

    let mut loops = Vec::new();
    let mut run: Vec<(f32, f32)> = Vec::new();

    for iy in 0..ny {
        let z0 = field[iy * nx + ix0];
        let z1 = field[iy * nx + ix1];
        let z = z0 + (z1 - z0) * frac;
        let y = y0 + iy as f32 * step_y;
        if z > 0.35 {
            run.push((y, z));
        } else if run.len() >= 2 {
            loops.push(run_to_yz_loop(&run));
            run.clear();
        } else {
            run.clear();
        }
    }
    if run.len() >= 2 {
        loops.push(run_to_yz_loop(&run));
    }

    loops
}

fn run_to_yz_loop(run: &[(f32, f32)]) -> Vec<Pt> {
    let mut pts = Vec::with_capacity(run.len() * 2);
    for &(y, z) in run {
        pts.push([y, z]);
    }
    for &(y, z) in run.iter().rev() {
        pts.push([y, -z]);
    }
    pts
}

fn compute_eye_plane(
    polygons: &[Vec<Pt>],
    eyes: BotSilhouetteEyes,
    depth: f32,
    fillet_radius: f32,
    bounds: &Bounds2D,
) -> EyePlane {
    let half_sep = eyes.spacing * 0.5;
    let left = [eyes.x - half_sep, eyes.y];
    let right = [eyes.x + half_sep, eyes.y];

    let sample_h = |x: f32, y: f32| {
        if is_inside_nonzero(polygons, x, y) {
            height_profile(edge_distance(polygons, x, y), depth, fillet_radius)
        } else {
            depth * 0.8
        }
    };

    let zl = sample_h(left[0], left[1]);
    let zr = sample_h(right[0], right[1]);
    let zc = sample_h(eyes.x, eyes.y);
    let surface_z = (zc * 0.5 + (zl + zr) * 0.25).max(depth * 0.72) + 0.55;

    let eps = 2.0_f32;
    let slope_x = (sample_h(eyes.x + eps, eyes.y) - sample_h(eyes.x - eps, eyes.y)) / (2.0 * eps);
    let slope_y = (sample_h(eyes.x, eyes.y + eps) - sample_h(eyes.x, eyes.y - eps)) / (2.0 * eps);

    let min_clearance =
        edge_distance(polygons, left[0], left[1]).min(edge_distance(polygons, right[0], right[1]));

    // Allow subtle readability boost up to 1.25x if generous edge clearance exists.
    let safe_boost = if min_clearance > BASE_EYE_RADIUS * eyes.scale * 2.2 {
        1.14
    } else {
        1.0
    };
    let effective_scale = (eyes.scale * safe_boost).clamp(0.5, 1.85);

    let eye_r = BASE_EYE_RADIUS * effective_scale;
    let max_shift = (min_clearance - eye_r - MIN_EYE_EDGE_CLEARANCE * 0.35).clamp(1.2, 6.2);
    let gaze_x = max_shift.min(bounds.width() * 0.085);
    let gaze_y = (max_shift * 0.72).min(bounds.height() * 0.068);

    EyePlane {
        center: [eyes.x, eyes.y],
        spacing: eyes.spacing,
        scale: effective_scale,
        surface_z,
        slope_x: slope_x.clamp(-0.35, 0.35),
        slope_y: slope_y.clamp(-0.35, 0.35),
        gaze_range: [gaze_x, gaze_y],
    }
}
