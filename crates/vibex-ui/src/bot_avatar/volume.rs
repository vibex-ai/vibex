//! 3D volume inference from a 2D silhouette via distance-based elliptical
//! cross-section slicing, with bounded in-memory caching for zero-allocation
//! per-frame animation.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use vibex_core::{BotSilhouetteEyes, BotSilhouetteSpec};

use super::path::{
    Bounds2D, Pt, edge_distance, is_inside_nonzero, parse_svg_path_to_polygons, polygons_bounds,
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

/// Resting geometric silhouette of a Bot's eyes before dynamic expression morphs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum EyeShape {
    /// Slender vertical rounded stadium bar (`| |`), crisp and modern.
    TallBar,
    /// Chunky tall vertical stadium pill (`❚ ❚`), bold and expressive.
    BoldPill,
    /// Friendly plump circular dot (`● ●`).
    RoundDot,
    /// Gentle upright oval (default for custom silhouettes).
    #[default]
    SoftOval,
}

/// Maps a built-in silhouette ID to its signature resting [`EyeShape`].
///
/// Adjacent presets in [`super::spec::gallery_presets`] intentionally alternate
/// eye shapes (including across the circular wrap seam) so the roster reads with
/// lively visual variety instead of every Bot sharing identical oval eyes.
pub fn eye_shape_for_silhouette_id(id: &str) -> EyeShape {
    match id {
        "preset-capsule" | "preset-sprout" | "preset-cube" | "preset-drop" | "preset-gem"
        | "mascot-robot" => EyeShape::TallBar,
        "preset-kitty" | "preset-star" | "preset-ghost" | "preset-crown" | "mascot-cat"
        | "mascot-fox" => EyeShape::BoldPill,
        "preset-orb" | "preset-puppy" | "preset-heart" | "preset-clover" | "mascot-bear"
        | "mascot-otter" => EyeShape::RoundDot,
        _ => EyeShape::SoftOval,
    }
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
    /// Signature resting eye geometry (tall bar, bold pill, round dot, or soft oval).
    pub shape: EyeShape,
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
    eye_shape: EyeShape,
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
        eye_shape: eye_shape_for_silhouette_id(&spec.id),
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
    let extrude_half_d = (depth * 0.72).clamp(2.0, 7.5);

    // Build 9 evenly spaced full-silhouette extrusion slices from back (-half_d)
    // to front (+half_d). Keeping every slice at the exact full contour eliminates
    // stepped concentric color-block bands across the face while preserving clean
    // 3D side-edge thickness during head turns, nods, and spins.
    const Z_SLICE_COUNT: usize = 9;
    let mut z_slices = Vec::with_capacity(Z_SLICE_COUNT);
    for i in 0..Z_SLICE_COUNT {
        let t = (i as f32 / (Z_SLICE_COUNT - 1) as f32) * 2.0 - 1.0;
        z_slices.push(VolumeSlice {
            coord: extrude_half_d * t,
            normalized: t.abs(),
            loops: polygons.clone(),
            fill_rule: SliceFillRule::NonZero,
        });
    }

    // Sample a flat-top height field matching `extrude_half_d` so vertical X-slices
    // used during edge-on mid-spin angles match the exact thickness of the Z-extrusion.
    let pad = 3.0_f32;
    let x0 = bounds.min_x - pad;
    let y0 = bounds.min_y - pad;
    let span_x = (bounds.width() + pad * 2.0).max(1.0);
    let span_y = (bounds.height() + pad * 2.0).max(1.0);
    let nx = 44_usize;
    let ny = 44_usize;
    let step_x = span_x / (nx - 1) as f32;
    let step_y = span_y / (ny - 1) as f32;
    let mut field = vec![0.0_f32; nx * ny];

    for iy in 0..ny {
        let y = y0 + iy as f32 * step_y;
        for ix in 0..nx {
            let x = x0 + ix as f32 * step_x;
            if is_inside_nonzero(&polygons, x, y) {
                field[iy * nx + ix] = extrude_half_d;
            }
        }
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

    let eye_shape = eye_shape_for_silhouette_id(&resolved_spec.id);
    let eye_plane = compute_eye_plane(
        &polygons,
        resolved_spec.eyes,
        eye_shape,
        extrude_half_d,
        &bounds,
    );

    AvatarVolume {
        id: resolved_spec.id,
        bounds,
        pivot,
        depth: extrude_half_d,
        base_polygons: polygons,
        z_slices,
        x_slices,
        eye_plane,
    }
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
    shape: EyeShape,
    depth: f32,
    bounds: &Bounds2D,
) -> EyePlane {
    let half_sep = eyes.spacing * 0.5;
    let left = [eyes.x - half_sep, eyes.y];
    let right = [eyes.x + half_sep, eyes.y];

    let surface_z = depth + 0.35;

    let min_clearance =
        edge_distance(polygons, left[0], left[1]).min(edge_distance(polygons, right[0], right[1]));

    // Allow subtle readability boost up to 1.14x if generous edge clearance exists.
    let safe_boost = if min_clearance > BASE_EYE_RADIUS * eyes.scale * 2.2 {
        1.14
    } else {
        1.0
    };
    let effective_scale = (eyes.scale * safe_boost).clamp(0.5, 1.85);

    let eye_r = BASE_EYE_RADIUS * effective_scale;
    let max_shift_x = (min_clearance - eye_r - MIN_EYE_EDGE_CLEARANCE * 0.25).clamp(1.6, 7.8);
    let eye_r_v = match shape {
        EyeShape::TallBar | EyeShape::BoldPill => eye_r * 1.45,
        EyeShape::RoundDot | EyeShape::SoftOval => eye_r,
    };
    let max_shift_y = (min_clearance - eye_r_v - MIN_EYE_EDGE_CLEARANCE * 0.2).clamp(1.2, 7.0);
    let gaze_x = max_shift_x.min(bounds.width() * 0.115);
    let gaze_y = (max_shift_y * 0.78).min(bounds.height() * 0.085);

    EyePlane {
        center: [eyes.x, eyes.y],
        spacing: eyes.spacing,
        scale: effective_scale,
        shape,
        surface_z,
        slope_x: 0.0,
        slope_y: 0.0,
        gaze_range: [gaze_x, gaze_y],
    }
}
