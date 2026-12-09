//! 3D volume inference from a 2D silhouette via distance-based elliptical
//! cross-section slicing, with bounded in-memory caching for zero-allocation
//! per-frame animation.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use vibex_core::{BotSilhouetteEyes, BotSilhouetteSpec};

use super::path::{
    Bounds2D, Pt, edge_distance, is_inside_nonzero, parse_svg_path_to_polygons, polygons_bounds,
    signed_area,
};
use super::sculpture::{AvatarSculpture, sculpture_for_id};
use super::spec::{BASE_EYE_RADIUS, MIN_EYE_EDGE_CLEARANCE, mascot_silhouette};

/// Default volumetric half-depth (in viewBox units) giving a plump, tactile 3D figurine form.
pub const DEFAULT_AVATAR_DEPTH: f32 = 11.5;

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

/// Precomputed smooth 3-band beveled perimeter loop for exact 3D sidewall & bevel rendering.
///
/// Each loop pairs the full-silhouette equator (`outer`) with a safely inset cap contour (`cap`)
/// having the exact same vertex count, plus verified outward 2D unit normals per edge (pointing
/// outside the solid for outer contours and into empty cavities for cutout holes such as Mug's handle).
#[derive(Debug, Clone)]
pub struct SidewallLoop {
    /// Full-silhouette equator loop at `z in [-mid_z, +mid_z]`.
    pub outer: Vec<Pt>,
    /// Safely inset beveled cap loop at `z = +/-depth` (same vertex count as `outer`).
    pub cap: Vec<Pt>,
    /// Verified outward 2D unit normal `[nx, ny]` for each edge `i -> (i + 1) % n`.
    pub edge_normals_2d: Vec<[f32; 2]>,
    /// Half-height of the central plump sidewall belt before front/back bevels taper inward.
    pub mid_z: f32,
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
    /// Beveled cap polygons at `z = +/-depth` (matching `sidewall_loops[i].cap`).
    pub cap_polygons: Vec<Vec<Pt>>,
    /// Precomputed 3-band beveled perimeter loops for smooth 360-degree 3D projection.
    pub sidewall_loops: Vec<SidewallLoop>,
    /// Cross-section slices stacked along Z (from `-depth` to `+depth`).
    pub z_slices: Vec<VolumeSlice>,
    /// Vertical cross-section profiles stacked along X (for steep side-yaw views).
    pub x_slices: Vec<VolumeSlice>,
    /// Eye placement & front surface depth.
    pub eye_plane: EyePlane,
    /// Optional true-3D sculptural assembly for built-in presets and mascots.
    pub sculpture: Option<AvatarSculpture>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct VolumeCacheKey {
    id: String,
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
    let clamped_depth = depth.clamp(3.0, 18.0);
    let key = VolumeCacheKey {
        id: spec.id.clone(),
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

    // Give compact, round silhouettes (like Orb or Capsule) extra sculptural heft so they
    // read as plump 3D figurines rather than thin coins when rotated.
    let bbox_area = (bounds.width() * bounds.height()).max(1.0);
    let net_area = polygons.iter().map(|lp| signed_area(lp)).sum::<f32>().abs();
    let fill_ratio = (net_area / bbox_area).clamp(0.25, 1.0);
    let plump_boost = if fill_ratio > 0.70 {
        1.0 + ((fill_ratio - 0.70) / 0.30) * 0.20
    } else {
        1.0
    };
    let extrude_half_d = (depth * 0.96 * plump_boost).clamp(3.0, 15.5);
    let mid_z = extrude_half_d * 0.56;
    let max_bevel = (extrude_half_d * 0.25).clamp(1.4, 3.0);

    // Precompute smooth, non-self-intersecting 3-band beveled sidewall loops & matching caps.
    let mut sidewall_loops = Vec::with_capacity(polygons.len());
    let mut cap_polygons = Vec::with_capacity(polygons.len());
    for raw_loop in &polygons {
        let cleaned = clean_sidewall_loop(raw_loop, 1.45);
        if cleaned.len() < 3 || signed_area(&cleaned).abs() < 2.0 {
            continue;
        }
        let outward_sign = detect_outward_sign(&polygons, &cleaned);
        let edge_normals_2d = compute_edge_normals(&cleaned, outward_sign);
        let cap = build_safe_inset_loop(&polygons, &cleaned, &edge_normals_2d, max_bevel);
        cap_polygons.push(cap.clone());
        sidewall_loops.push(SidewallLoop {
            outer: cleaned,
            cap,
            edge_normals_2d,
            mid_z,
        });
    }
    if cap_polygons.is_empty() {
        cap_polygons = polygons.clone();
    }

    // Retain 9 full-contour Z-slices for compatibility & fallback queries.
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

    // Sample vertical cross-section height field for compatibility queries.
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
    let sculpture = sculpture_for_id(&resolved_spec.id);

    AvatarVolume {
        id: resolved_spec.id,
        bounds,
        pivot,
        depth: extrude_half_d,
        base_polygons: polygons,
        cap_polygons,
        sidewall_loops,
        z_slices,
        x_slices,
        eye_plane,
        sculpture,
    }
}

/// Decimates micro-segments along a closed loop while preserving crisp corners,
/// yielding smooth ~40–72 vertex contours ideal for fast real-time 3D sidewall quads.
fn clean_sidewall_loop(pts: &[Pt], min_edge_len: f32) -> Vec<Pt> {
    if pts.len() <= 4 {
        return pts.to_vec();
    }
    let min_d2 = min_edge_len * min_edge_len;
    let n = pts.len();
    let mut out: Vec<Pt> = Vec::with_capacity(n);

    for i in 0..n {
        let prev = pts[(i + n - 1) % n];
        let curr = pts[i];
        let next = pts[(i + 1) % n];

        // Always keep sharp corners (> ~22 deg bend) so crisp geometric presets stay sharp.
        let v1 = [curr[0] - prev[0], curr[1] - prev[1]];
        let v2 = [next[0] - curr[0], next[1] - curr[1]];
        let l1 = v1[0].hypot(v1[1]);
        let l2 = v2[0].hypot(v2[1]);
        let is_corner = if l1 > 1e-4 && l2 > 1e-4 {
            let dot = (v1[0] * v2[0] + v1[1] * v2[1]) / (l1 * l2);
            dot < 0.925
        } else {
            false
        };

        if let Some(&last) = out.last() {
            let dx = curr[0] - last[0];
            let dy = curr[1] - last[1];
            if !is_corner && dx * dx + dy * dy < min_d2 {
                continue;
            }
        }
        out.push(curr);
    }

    // Avoid closing micro-edge back to first vertex.
    while out.len() > 4 {
        let first = out[0];
        let last = *out.last().unwrap();
        let dx = first[0] - last[0];
        let dy = first[1] - last[1];
        if dx * dx + dy * dy < min_d2 * 0.45 {
            out.pop();
        } else {
            break;
        }
    }

    if out.len() < 3 { pts.to_vec() } else { out }
}

/// Determines whether `(+dy, -dx)` (`+1.0`) or `(-dy, +dx)` (`-1.0`) points strictly outside
/// the solid for this closed loop (works identically for CW/CCW outer loops and cutout holes).
fn detect_outward_sign(all_polygons: &[Vec<Pt>], loop_pts: &[Pt]) -> f32 {
    let n = loop_pts.len();
    let mut pos_votes = 0_i32;
    let mut neg_votes = 0_i32;

    for i in 0..n {
        let a = loop_pts[i];
        let b = loop_pts[(i + 1) % n];
        let dx = b[0] - a[0];
        let dy = b[1] - a[1];
        let len = dx.hypot(dy);
        if len < 0.25 {
            continue;
        }
        let nx = dy / len;
        let ny = -dx / len;
        let mx = (a[0] + b[0]) * 0.5;
        let my = (a[1] + b[1]) * 0.5;
        let eps = 0.35_f32;
        let pos_inside = is_inside_nonzero(all_polygons, mx + nx * eps, my + ny * eps);
        let neg_inside = is_inside_nonzero(all_polygons, mx - nx * eps, my - ny * eps);
        if !pos_inside && neg_inside {
            pos_votes += 1;
        } else if pos_inside && !neg_inside {
            neg_votes += 1;
        }
    }

    if pos_votes >= neg_votes { 1.0 } else { -1.0 }
}

fn compute_edge_normals(loop_pts: &[Pt], outward_sign: f32) -> Vec<[f32; 2]> {
    let n = loop_pts.len();
    let mut normals = Vec::with_capacity(n);
    for i in 0..n {
        let a = loop_pts[i];
        let b = loop_pts[(i + 1) % n];
        let dx = b[0] - a[0];
        let dy = b[1] - a[1];
        let len = dx.hypot(dy);
        if len > 1e-5 {
            normals.push([(dy / len) * outward_sign, (-dx / len) * outward_sign]);
        } else {
            normals.push([0.0, -1.0]);
        }
    }
    normals
}

/// Computes a smooth, guaranteed non-self-intersecting beveled cap loop shifted strictly
/// into the solid interior from `loop_pts` (tapers gracefully on thin ears, tails, and handles).
fn build_safe_inset_loop(
    all_polygons: &[Vec<Pt>],
    loop_pts: &[Pt],
    edge_normals_2d: &[[f32; 2]],
    max_bevel: f32,
) -> Vec<Pt> {
    let n = loop_pts.len();
    if n < 3 || max_bevel <= 0.05 {
        return loop_pts.to_vec();
    }

    let mut inward_dirs: Vec<[f32; 2]> = Vec::with_capacity(n);
    let mut dists: Vec<f32> = Vec::with_capacity(n);

    for i in 0..n {
        let n_prev = edge_normals_2d[(i + n - 1) % n];
        let n_next = edge_normals_2d[i];
        // Inward direction is opposite the outward normal.
        let ix = -(n_prev[0] + n_next[0]);
        let iy = -(n_prev[1] + n_next[1]);
        let ilen = ix.hypot(iy);
        let dir = if ilen > 1e-4 {
            [ix / ilen, iy / ilen]
        } else {
            [-n_next[0], -n_next[1]]
        };
        let dot = (dir[0] * (-n_next[0]) + dir[1] * (-n_next[1])).max(0.55);
        let miter = (1.0 / dot).min(1.25);

        let p = loop_pts[i];
        let mut d = max_bevel * miter;
        // Shrink inset until both the cap point and 2.3x clearance stay strictly inside the solid
        // so opposite walls of thin handles/ears never cross.
        let mut accepted = 0.0_f32;
        for _ in 0..6 {
            let p1 = [p[0] + dir[0] * d, p[1] + dir[1] * d];
            let p2 = [p[0] + dir[0] * (d * 2.25), p[1] + dir[1] * (d * 2.25)];
            if is_inside_nonzero(all_polygons, p1[0], p1[1])
                && is_inside_nonzero(all_polygons, p2[0], p2[1])
            {
                accepted = d;
                break;
            }
            d *= 0.55;
        }
        inward_dirs.push(dir);
        dists.push(accepted);
    }

    // Two gentle smoothing passes keep bevel width transitions silky from wide bodies to thin tips.
    for _ in 0..2 {
        let prev = dists.clone();
        for i in 0..n {
            let a = prev[(i + n - 1) % n];
            let b = prev[i];
            let c = prev[(i + 1) % n];
            dists[i] = (0.25 * a + 0.5 * b + 0.25 * c).min(prev[i] * 1.12);
        }
    }

    // Prevent any inset edge from flipping direction relative to its original edge.
    for _ in 0..4 {
        let mut any_flipped = false;
        for i in 0..n {
            let j = (i + 1) % n;
            let pa = loop_pts[i];
            let pb = loop_pts[j];
            let qa = [
                pa[0] + inward_dirs[i][0] * dists[i],
                pa[1] + inward_dirs[i][1] * dists[i],
            ];
            let qb = [
                pb[0] + inward_dirs[j][0] * dists[j],
                pb[1] + inward_dirs[j][1] * dists[j],
            ];
            let orig = [pb[0] - pa[0], pb[1] - pa[1]];
            let inset = [qb[0] - qa[0], qb[1] - qa[1]];
            let orig_len2 = orig[0] * orig[0] + orig[1] * orig[1];
            if orig_len2 > 1e-4 && (orig[0] * inset[0] + orig[1] * inset[1]) <= orig_len2 * 0.12 {
                dists[i] *= 0.45;
                dists[j] *= 0.45;
                any_flipped = true;
            }
        }
        if !any_flipped {
            break;
        }
    }

    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let p = loop_pts[i];
        out.push([
            p[0] + inward_dirs[i][0] * dists[i],
            p[1] + inward_dirs[i][1] * dists[i],
        ]);
    }

    let orig_area = signed_area(loop_pts);
    let inset_area = signed_area(&out);
    if orig_area.signum() != inset_area.signum() || inset_area.abs() < 4.0 {
        return loop_pts.to_vec();
    }
    out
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

    let surface_z = depth + 0.55;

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
