//! Pure-geometry multi-part 3D volume inference from a 2D SVG silhouette.
//!
//! Decomposes any monochrome `0 0 100 100` SVG path into filled outline parts
//! and enclosed cutout holes, automatically classifies each part as a solid of
//! revolution (`RevolveY`, `RevolveX`) or smoothly filleted inflation
//! (`Inflate`), and precomputes three orthogonal cross-section stacks (`Z`, `X`,
//! `Y`) plus per-eye surface tangent planes for seamless 360° × ±85° rendering.

use std::collections::{HashMap, VecDeque};
use std::f32::consts::FRAC_PI_2;
use std::sync::{Arc, Mutex, OnceLock};

use vibex_core::{BotSilhouetteEyes, BotSilhouetteSpec};

use super::path::{
    Bounds2D, Pt, edge_distance, extract_level_contours, parse_svg_path_to_polygons, poly_winding,
    polygons_bounds, seg_dist_sq, signed_area, simplify_closed_loop,
};
use super::spec::{BASE_EYE_RADIUS, MIN_EYE_EDGE_CLEARANCE};

/// Default depth reference passed by callers (maps to `depth_scale = 1.0`).
pub const DEFAULT_AVATAR_DEPTH: f32 = 11.5;

/// Fill rule for a rendered slice polygon set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SliceFillRule {
    NonZero,
    EvenOdd,
}

/// Automatically inferred 3D volumetric form for an individual silhouette part.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VolumePartKind {
    /// Solid of revolution around the part's vertical symmetry axis (`x = axis`).
    RevolveY,
    /// Solid of revolution around a shared horizontal symmetry axis (`y = axis`).
    RevolveX,
    /// Rounded pillow/pebble slab with an elliptical edge fillet.
    Inflate,
}

/// Single planar cross-section slice along `Z`, `X`, or `Y` for a [`VolumePart`].
#[derive(Debug, Clone)]
pub struct PartSlice {
    /// Plane coordinate along the stack normal axis (`z`, `x`, or `y` in viewBox space).
    pub at: f32,
    /// Conservative inward distance from the silhouette rim (used to cull hidden Z-slices).
    pub inset: f32,
    /// Closed polygon loops:
    /// - `z_slices`: `(x, y)` in viewBox space at `z = at`
    /// - `x_slices`: `(z, y)` at `x = at`
    /// - `y_slices`: `(x, z)` at `y = at`
    pub loops: Vec<Vec<Pt>>,
    pub fill_rule: SliceFillRule,
}

/// Flattened cross-section slice exposed for summary inspection & tests.
#[derive(Debug, Clone)]
pub struct VolumeSlice {
    /// Coordinate along the slice normal axis (`z` for Z-slices, `x - cx` for X-slices).
    pub coord: f32,
    /// Normalized depth weight in `0.0..=1.0` (`0` = core/midplane, `1` = outermost cap).
    pub normalized: f32,
    /// Closed polygon loops in `(x, y)` (for Z-slices) or `(z, y)` (for X-slices).
    pub loops: Vec<Vec<Pt>>,
    pub fill_rule: SliceFillRule,
}

/// Sampled 1D radius profile for a solid of revolution (`RevolveY` or `RevolveX`).
#[derive(Debug, Clone)]
struct RevolveProfile {
    axis: f32,
    t_min: f32,
    t_max: f32,
    max_radius: f32,
    radii: Vec<f32>,
}

impl RevolveProfile {
    #[inline]
    fn radius_at(&self, t: f32) -> f32 {
        if t < self.t_min || t > self.t_max || self.radii.is_empty() {
            return 0.0;
        }
        let span = (self.t_max - self.t_min).max(1e-4);
        let u = ((t - self.t_min) / span).clamp(0.0, 1.0);
        let n = self.radii.len();
        if n == 1 {
            return self.radii[0];
        }
        let f = u * (n - 1) as f32;
        let i0 = (f.floor() as usize).min(n - 1);
        let i1 = (i0 + 1).min(n - 1);
        let frac = f - i0 as f32;
        self.radii[i0] + (self.radii[i1] - self.radii[i0]) * frac
    }
}

/// Independent 3D volumetric component inferred from one outline subpath and its holes.
#[derive(Debug, Clone)]
pub struct VolumePart {
    pub kind: VolumePartKind,
    pub bounds: Bounds2D,
    /// Maximum half-thickness along Z.
    pub half_depth: f32,
    /// Revolution axis (`x` for `RevolveY`, `y` for `RevolveX`, `0.0` for `Inflate`).
    pub axis: f32,
    pub outline: Vec<Pt>,
    pub holes: Vec<Vec<Pt>>,
    pub z_slices: Vec<PartSlice>,
    pub x_slices: Vec<PartSlice>,
    pub y_slices: Vec<PartSlice>,
    depth_scale: f32,
    profile: Option<RevolveProfile>,
    grid_x0: f32,
    grid_y0: f32,
    grid_step: f32,
    grid_nx: usize,
    grid_ny: usize,
    heights: Vec<f32>,
}

impl VolumePart {
    /// Evaluates the front surface height `z >= 0` at viewBox point `(x, y)`.
    pub fn height_at(&self, x: f32, y: f32) -> f32 {
        if let Some(prof) = &self.profile {
            let (r, offset) = match self.kind {
                VolumePartKind::RevolveY => (prof.radius_at(y), x - prof.axis),
                VolumePartKind::RevolveX => (prof.radius_at(x), y - prof.axis),
                VolumePartKind::Inflate => (0.0, 0.0),
            };
            if r <= 0.0 || offset.abs() >= r {
                return 0.0;
            }
            return (r * r - offset * offset).max(0.0).sqrt() * self.depth_scale;
        }

        self.sample_height_grid(x, y)
    }

    fn sample_height_grid(&self, x: f32, y: f32) -> f32 {
        if self.grid_nx < 2 || self.grid_ny < 2 || self.heights.is_empty() {
            return 0.0;
        }
        let fx = (x - self.grid_x0) / self.grid_step;
        let fy = (y - self.grid_y0) / self.grid_step;
        if fx < 0.0 || fy < 0.0 || fx > (self.grid_nx - 1) as f32 || fy > (self.grid_ny - 1) as f32
        {
            return 0.0;
        }
        let ix0 = (fx.floor() as usize).min(self.grid_nx - 2);
        let iy0 = (fy.floor() as usize).min(self.grid_ny - 2);
        let tx = (fx - ix0 as f32).clamp(0.0, 1.0);
        let ty = (fy - iy0 as f32).clamp(0.0, 1.0);

        let h00 = self.heights[iy0 * self.grid_nx + ix0];
        let h10 = self.heights[iy0 * self.grid_nx + ix0 + 1];
        let h01 = self.heights[(iy0 + 1) * self.grid_nx + ix0];
        let h11 = self.heights[(iy0 + 1) * self.grid_nx + ix0 + 1];

        let top = h00 + (h10 - h00) * tx;
        let bot = h01 + (h11 - h01) * tx;
        top + (bot - top) * ty
    }

    /// Evaluates `(z, dz/dx, dz/dy)` on this part's front surface at `(x, y)`.
    pub fn surface_tangent(&self, x: f32, y: f32) -> (f32, f32, f32) {
        let z = self.height_at(x, y);
        let h = 0.85_f32;
        let dzdx = (self.height_at(x + h, y) - self.height_at(x - h, y)) / (2.0 * h);
        let dzdy = (self.height_at(x, y + h) - self.height_at(x, y - h)) / (2.0 * h);
        (z, dzdx.clamp(-1.65, 1.65), dzdy.clamp(-1.65, 1.65))
    }

    /// Inward clearance from `(x, y)` to this part's outer boundary and any holes.
    fn clearance_at(&self, x: f32, y: f32) -> f32 {
        let mut best = single_poly_edge_distance(&self.outline, x, y);
        for hole in &self.holes {
            best = best.min(single_poly_edge_distance(hole, x, y));
        }
        best
    }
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
        "preset-capsule" | "preset-sprout" | "preset-cube" | "preset-drop" | "preset-gem" => {
            EyeShape::TallBar
        }
        "preset-orb" | "preset-kitty" | "preset-star" | "preset-ghost" | "preset-crown" => {
            EyeShape::BoldPill
        }
        "preset-puppy" | "preset-heart" | "preset-clover" => EyeShape::RoundDot,
        _ => EyeShape::SoftOval,
    }
}

/// Per-eye tangent plane sampled on the curved 3D host surface.
#[derive(Debug, Clone, Copy)]
pub struct EyeAnchor {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub dzdx: f32,
    pub dzdy: f32,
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
    /// Average front surface Z coordinate where the eyes sit.
    pub surface_z: f32,
    /// Horizontal surface slope `dz/dx` at the midpoint.
    pub slope_x: f32,
    /// Vertical surface slope `dz/dy` at the midpoint.
    pub slope_y: f32,
    /// Maximum safe gaze offset in `(dx, dy)` before approaching the outline.
    pub gaze_range: [f32; 2],
    /// Index into `AvatarVolume::parts` for the host part carrying the eyes.
    pub host_part: usize,
    /// Resting left-eye surface tangent anchor.
    pub left: EyeAnchor,
    /// Resting right-eye surface tangent anchor.
    pub right: EyeAnchor,
}

/// Precomputed 3D volumetric representation of any 2D silhouette.
#[derive(Debug, Clone)]
pub struct AvatarVolume {
    pub id: String,
    pub bounds: Bounds2D,
    /// Pivot point `(cx, cy)` around which 3D rotations occur.
    pub pivot: Pt,
    /// Maximum half-thickness across all inferred parts.
    pub depth: f32,
    /// Original parsed silhouette polygons at `z = 0`.
    pub base_polygons: Vec<Vec<Pt>>,
    /// Decomposed, automatically classified 3D parts (purely geometry-driven).
    pub parts: Vec<VolumePart>,
    /// Summary Z-slices aggregated across parts.
    pub z_slices: Vec<VolumeSlice>,
    /// Summary X-slices aggregated across parts.
    pub x_slices: Vec<VolumeSlice>,
    /// Eye placement & curved front surface tangent geometry.
    pub eye_plane: EyePlane,
}

impl AvatarVolume {
    /// Evaluates the front surface `(z, dz/dx, dz/dy)` under an eye at `(x, y)`,
    /// preferring the host eye part and falling back to the tallest covering part.
    pub fn sample_eye_surface(&self, x: f32, y: f32) -> (f32, f32, f32) {
        if let Some(host) = self.parts.get(self.eye_plane.host_part) {
            let (z, dzdx, dzdy) = host.surface_tangent(x, y);
            if z > 0.25 {
                return (z, dzdx, dzdy);
            }
        }
        let mut best = (self.eye_plane.surface_z, 0.0_f32, 0.0_f32);
        let mut best_z = 0.0_f32;
        for part in &self.parts {
            let (z, dzdx, dzdy) = part.surface_tangent(x, y);
            if z > best_z {
                best_z = z;
                best = (z, dzdx, dzdy);
            }
        }
        best
    }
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

struct VolumeLruCache {
    capacity: usize,
    entries: HashMap<VolumeCacheKey, Arc<AvatarVolume>>,
    order: VecDeque<VolumeCacheKey>,
}

impl VolumeLruCache {
    fn new(capacity: usize) -> Self {
        Self {
            capacity,
            entries: HashMap::with_capacity(capacity),
            order: VecDeque::with_capacity(capacity),
        }
    }

    fn touch(&mut self, key: &VolumeCacheKey) {
        if self.order.back() == Some(key) {
            return;
        }
        if let Some(pos) = self.order.iter().position(|entry| entry == key)
            && let Some(found) = self.order.remove(pos)
        {
            self.order.push_back(found);
        }
    }

    fn get(&mut self, key: &VolumeCacheKey) -> Option<Arc<AvatarVolume>> {
        let hit = self.entries.get(key).map(Arc::clone)?;
        self.touch(key);
        Some(hit)
    }

    fn insert(&mut self, key: VolumeCacheKey, value: Arc<AvatarVolume>) -> Arc<AvatarVolume> {
        if let Some(existing) = self.entries.get(&key) {
            let cloned = Arc::clone(existing);
            self.touch(&key);
            return cloned;
        }
        if self.capacity == 0 {
            return value;
        }
        while self.entries.len() >= self.capacity {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            self.entries.remove(&oldest);
        }
        self.order.push_back(key.clone());
        self.entries.insert(key, Arc::clone(&value));
        value
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.len()
    }
}

fn volume_cache() -> &'static Mutex<VolumeLruCache> {
    static CACHE: OnceLock<Mutex<VolumeLruCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(VolumeLruCache::new(MAX_CACHE_ENTRIES)))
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

    {
        let mut guard = volume_cache()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(hit) = guard.get(&key) {
            return hit;
        }
    }

    let built = Arc::new(build_volume(spec, clamped_depth));

    let mut guard = volume_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard.insert(key, built)
}

struct RawPart {
    outline: Vec<Pt>,
    holes: Vec<Vec<Pt>>,
    bounds: Bounds2D,
    area: f32,
}

/// Builds a 3D volumetric representation purely from the silhouette's 2D path geometry.
pub fn build_volume(spec: &BotSilhouetteSpec, depth: f32) -> AvatarVolume {
    let (resolved_spec, polygons) = match parse_svg_path_to_polygons(&spec.body_path) {
        Ok(polys) if !polys.is_empty() => (spec.clone(), polys),
        _ => {
            let fallback = vibex_core::default_bot_silhouette();
            let polys = parse_svg_path_to_polygons(&fallback.body_path).unwrap_or_default();
            (fallback, polys)
        }
    };

    let depth_scale = (depth / DEFAULT_AVATAR_DEPTH).clamp(0.4, 1.35);
    let bounds = polygons_bounds(&polygons);
    let pivot = bounds.center();
    let raw_parts = decompose_parts(&polygons);

    // Check if the entire silhouette is a horizontal solid of revolution (e.g. a pill/capsule).
    let body_w = bounds.width();
    let body_h = bounds.height();
    let shared_axis_y = (bounds.min_y + bounds.max_y) * 0.5;
    let try_revolve_x = body_w >= body_h * 1.15 && raw_parts.iter().all(|p| p.holes.is_empty());
    let revolve_x_profiles: Option<Vec<RevolveProfile>> = if try_revolve_x {
        let mut profiles = Vec::with_capacity(raw_parts.len());
        let mut all_ok = !raw_parts.is_empty();
        for rp in &raw_parts {
            if let Some(prof) = revolve_profile_x(&rp.outline, &rp.bounds, shared_axis_y) {
                let bbox_area = (rp.bounds.width() * rp.bounds.height()).max(1.0);
                let fill_ratio = (rp.area / bbox_area).clamp(0.0, 1.0);
                // Exclude plain sharp-cornered horizontal rectangles; include rounded capsules & spindles.
                if raw_parts.len() == 1 && fill_ratio > 0.94 {
                    all_ok = false;
                    break;
                }
                profiles.push(prof);
            } else {
                all_ok = false;
                break;
            }
        }
        if all_ok { Some(profiles) } else { None }
    } else {
        None
    };

    let mut parts = Vec::with_capacity(raw_parts.len());
    for (idx, rp) in raw_parts.into_iter().enumerate() {
        let part = if let Some(ref x_profiles) = revolve_x_profiles {
            build_revolve_part(
                rp,
                VolumePartKind::RevolveX,
                x_profiles[idx].clone(),
                depth_scale,
            )
        } else if let Some(prof) = classify_revolve_y(&rp) {
            build_revolve_part(rp, VolumePartKind::RevolveY, prof, depth_scale)
        } else {
            build_inflate_part(rp, depth_scale)
        };
        parts.push(part);
    }

    let max_depth = parts
        .iter()
        .map(|p| p.half_depth)
        .fold(0.0_f32, f32::max)
        .max(3.0);

    // Aggregate summary Z/X slices for inspection and compatibility queries.
    let z_slices: Vec<VolumeSlice> = parts
        .iter()
        .flat_map(|p| {
            let denom = p.half_depth.max(1e-3);
            p.z_slices.iter().map(move |s| VolumeSlice {
                coord: s.at,
                normalized: (s.at.abs() / denom).clamp(0.0, 1.0),
                loops: s.loops.clone(),
                fill_rule: s.fill_rule,
            })
        })
        .collect();

    let x_slices: Vec<VolumeSlice> = parts
        .iter()
        .flat_map(|p| {
            let half_w = (p.bounds.width() * 0.5).max(1e-3);
            let cx = p.bounds.center()[0];
            p.x_slices.iter().map(move |s| VolumeSlice {
                coord: s.at - pivot[0],
                normalized: ((s.at - cx).abs() / half_w).clamp(0.0, 1.0),
                loops: s.loops.clone(),
                fill_rule: s.fill_rule,
            })
        })
        .collect();

    let eye_shape = eye_shape_for_silhouette_id(&resolved_spec.id);
    let eye_plane = compute_eye_plane(
        &parts,
        &polygons,
        resolved_spec.eyes,
        eye_shape,
        max_depth,
        &bounds,
    );

    AvatarVolume {
        id: resolved_spec.id,
        bounds,
        pivot,
        depth: max_depth,
        base_polygons: polygons,
        parts,
        z_slices,
        x_slices,
        eye_plane,
    }
}

/// Decomposes parsed SVG subpaths into filled outlines paired with any enclosed cutout holes.
fn decompose_parts(polygons: &[Vec<Pt>]) -> Vec<RawPart> {
    let mut valid: Vec<(Vec<Pt>, f32)> = polygons
        .iter()
        .filter_map(|p| {
            let a = signed_area(p);
            if p.len() >= 3 && a.abs() >= 1.5 {
                Some((p.clone(), a))
            } else {
                None
            }
        })
        .collect();

    if valid.is_empty() {
        return Vec::new();
    }

    let dominant_sign = valid
        .iter()
        .max_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))
        .map(|(_, a)| a.signum())
        .unwrap_or(1.0);

    let mut outlines: Vec<(Vec<Pt>, f32, Bounds2D)> = Vec::new();
    let mut hole_candidates: Vec<(Vec<Pt>, f32)> = Vec::new();

    for (poly, area) in valid.drain(..) {
        if area.signum() == dominant_sign {
            let b = polygons_bounds(std::slice::from_ref(&poly));
            outlines.push((poly, area.abs(), b));
        } else {
            hole_candidates.push((poly, area.abs()));
        }
    }

    let mut holes_for_outline: Vec<Vec<Vec<Pt>>> = vec![Vec::new(); outlines.len()];

    for (cand, cand_area) in hole_candidates {
        let probe = polygon_probe_point(&cand);
        let mut best_owner: Option<(usize, f32)> = None;
        for (idx, (outline, outline_area, ob)) in outlines.iter().enumerate() {
            if *outline_area <= cand_area {
                continue;
            }
            if probe[0] < ob.min_x
                || probe[0] > ob.max_x
                || probe[1] < ob.min_y
                || probe[1] > ob.max_y
            {
                continue;
            }
            if poly_winding(outline, probe[0], probe[1]) != 0
                && best_owner.is_none_or(|(_, ba)| *outline_area < ba)
            {
                best_owner = Some((idx, *outline_area));
            }
        }

        if let Some((owner_idx, _)) = best_owner {
            holes_for_outline[owner_idx].push(cand);
        } else {
            // Unenclosed opposite-winding subpath: treat as an additional filled part
            // by reversing its winding to match the dominant outer orientation.
            let mut flipped = cand;
            flipped.reverse();
            let b = polygons_bounds(std::slice::from_ref(&flipped));
            outlines.push((flipped, cand_area, b));
            holes_for_outline.push(Vec::new());
        }
    }

    outlines
        .into_iter()
        .zip(holes_for_outline)
        .map(|((outline, area, bounds), holes)| {
            let hole_area: f32 = holes.iter().map(|h| signed_area(h).abs()).sum();
            RawPart {
                outline,
                holes,
                bounds,
                area: (area - hole_area).max(1.0),
            }
        })
        .collect()
}

/// Returns a [`RevolveProfile`] if `rp` qualifies purely geometrically as a vertical
/// solid of revolution (`RevolveY`).
fn classify_revolve_y(rp: &RawPart) -> Option<RevolveProfile> {
    if !rp.holes.is_empty() {
        return None;
    }
    let w = rp.bounds.width();
    let h = rp.bounds.height();
    if w < 3.0 || h < 3.0 {
        return None;
    }
    let bbox_area = (w * h).max(1.0);
    let fill_ratio = (rp.area / bbox_area).clamp(0.0, 1.0);

    // Rounded/tapered shapes (spheres, oval heads, sitting torsos, teardrops, crystals)
    // have fill_ratio <= 0.855, whereas vertical cylinders (mugs, bottles, stems) have h > w.
    // Boxy squares/squircles (fill_ratio > 0.855 and h <= w) stay beveled Inflate blocks.
    let shape_allows_revolve = fill_ratio <= 0.855 || h >= w * 1.02;
    if !shape_allows_revolve {
        return None;
    }

    let axis_x = (rp.bounds.min_x + rp.bounds.max_x) * 0.5;
    revolve_profile_y(&rp.outline, &rp.bounds, axis_x)
}

fn revolve_profile_y(outline: &[Pt], bounds: &Bounds2D, axis_x: f32) -> Option<RevolveProfile> {
    let w = bounds.width();
    let h = bounds.height();
    if w < 2.0 || h < 2.0 {
        return None;
    }
    const SAMPLES: usize = 64;
    let margin = h * 0.015;
    let y_start = bounds.min_y + margin;
    let y_end = bounds.max_y - margin;
    let tol = (0.045 * w).max(0.95);

    let mut radii = Vec::with_capacity(SAMPLES);
    let mut max_radius = 0.0_f32;
    let mut xs = Vec::with_capacity(8);

    for i in 0..SAMPLES {
        let u = (i as f32 + 0.5) / SAMPLES as f32;
        let y = y_start + (y_end - y_start) * u;
        xs.clear();
        horizontal_crossings(outline, y, &mut xs);
        if xs.len() != 2 {
            return None;
        }
        let mid = (xs[0] + xs[1]) * 0.5;
        if (mid - axis_x).abs() > tol {
            return None;
        }
        let r = ((xs[1] - xs[0]) * 0.5).max(0.0);
        max_radius = max_radius.max(r);
        radii.push(r);
    }

    if max_radius < 1.5 {
        return None;
    }
    Some(RevolveProfile {
        axis: axis_x,
        t_min: bounds.min_y,
        t_max: bounds.max_y,
        max_radius,
        radii,
    })
}

fn revolve_profile_x(outline: &[Pt], bounds: &Bounds2D, axis_y: f32) -> Option<RevolveProfile> {
    let w = bounds.width();
    let h = bounds.height();
    if w < 2.0 || h < 2.0 {
        return None;
    }
    const SAMPLES: usize = 64;
    let margin = w * 0.015;
    let x_start = bounds.min_x + margin;
    let x_end = bounds.max_x - margin;
    let tol = (0.045 * h).max(0.95);

    let mut radii = Vec::with_capacity(SAMPLES);
    let mut max_radius = 0.0_f32;
    let mut ys = Vec::with_capacity(8);

    for i in 0..SAMPLES {
        let u = (i as f32 + 0.5) / SAMPLES as f32;
        let x = x_start + (x_end - x_start) * u;
        ys.clear();
        vertical_crossings(outline, x, &mut ys);
        if ys.len() != 2 {
            return None;
        }
        let mid = (ys[0] + ys[1]) * 0.5;
        if (mid - axis_y).abs() > tol {
            return None;
        }
        let r = ((ys[1] - ys[0]) * 0.5).max(0.0);
        max_radius = max_radius.max(r);
        radii.push(r);
    }

    if max_radius < 1.5 {
        return None;
    }
    Some(RevolveProfile {
        axis: axis_y,
        t_min: bounds.min_x,
        t_max: bounds.max_x,
        max_radius,
        radii,
    })
}

fn horizontal_crossings(poly: &[Pt], y: f32, out: &mut Vec<f32>) {
    let n = poly.len();
    for i in 0..n {
        let a = poly[i];
        let b = poly[(i + 1) % n];
        if (a[1] <= y && b[1] > y) || (b[1] <= y && a[1] > y) {
            let t = (y - a[1]) / (b[1] - a[1]);
            out.push(a[0] + t * (b[0] - a[0]));
        }
    }
    out.sort_by(|a, b| a.total_cmp(b));
}

fn vertical_crossings(poly: &[Pt], x: f32, out: &mut Vec<f32>) {
    let n = poly.len();
    for i in 0..n {
        let a = poly[i];
        let b = poly[(i + 1) % n];
        if (a[0] <= x && b[0] > x) || (b[0] <= x && a[0] > x) {
            let t = (x - a[0]) / (b[0] - a[0]);
            out.push(a[1] + t * (b[1] - a[1]));
        }
    }
    out.sort_by(|a, b| a.total_cmp(b));
}

fn part_grid_params(bounds: &Bounds2D) -> (f32, f32, f32, usize, usize) {
    let min_dim = bounds.width().min(bounds.height()).max(6.0);
    let step = (min_dim / 26.0).clamp(0.65, 1.25);
    let pad = step * 2.0;
    let x0 = bounds.min_x - pad;
    let y0 = bounds.min_y - pad;
    let nx = (((bounds.width() + pad * 2.0) / step).ceil() as usize + 1).clamp(12, 96);
    let ny = (((bounds.height() + pad * 2.0) / step).ceil() as usize + 1).clamp(12, 96);
    (x0, y0, step, nx, ny)
}

fn sample_part_signed_distance(
    outline: &[Pt],
    holes: &[Vec<Pt>],
    x0: f32,
    y0: f32,
    step: f32,
    nx: usize,
    ny: usize,
) -> (Vec<f32>, f32) {
    let mut sd = vec![0.0_f32; nx * ny];
    let mut max_sd = 0.0_f32;

    for iy in 0..ny {
        let y = y0 + iy as f32 * step;
        for ix in 0..nx {
            let x = x0 + ix as f32 * step;
            let in_outline = poly_winding(outline, x, y) != 0;
            let in_hole = in_outline && holes.iter().any(|h| poly_winding(h, x, y) != 0);
            let inside = in_outline && !in_hole;

            let mut d = single_poly_edge_distance(outline, x, y);
            for hole in holes {
                d = d.min(single_poly_edge_distance(hole, x, y));
            }
            if inside {
                sd[iy * nx + ix] = d;
                if d > max_sd {
                    max_sd = d;
                }
            } else {
                sd[iy * nx + ix] = -d;
            }
        }
    }

    (sd, max_sd)
}

fn build_revolve_part(
    rp: RawPart,
    kind: VolumePartKind,
    profile: RevolveProfile,
    depth_scale: f32,
) -> VolumePart {
    let (x0, y0, step, nx, ny) = part_grid_params(&rp.bounds);
    let (sd, _) = sample_part_signed_distance(&rp.outline, &rp.holes, x0, y0, step, nx, ny);
    let half_depth = (profile.max_radius * depth_scale).clamp(2.5, 40.0);
    let eff_scale = half_depth / profile.max_radius.max(1e-4);

    let mut heights = vec![0.0_f32; nx * ny];
    for iy in 0..ny {
        let y = y0 + iy as f32 * step;
        for ix in 0..nx {
            let x = x0 + ix as f32 * step;
            let idx = iy * nx + ix;
            if sd[idx] <= 0.0 {
                continue;
            }
            let (r, off) = match kind {
                VolumePartKind::RevolveY => (profile.radius_at(y), x - profile.axis),
                VolumePartKind::RevolveX => (profile.radius_at(x), y - profile.axis),
                VolumePartKind::Inflate => (0.0, 0.0),
            };
            let h2 = r * r - off * off;
            if h2 > 0.0 {
                heights[idx] = h2.sqrt() * eff_scale;
            }
        }
    }

    // Build Z-slice stack: core exact outline + angle-spaced level-set contours.
    let mut z_slices = Vec::new();
    let mut core_loops = Vec::with_capacity(1 + rp.holes.len());
    core_loops.push(rp.outline.clone());
    core_loops.extend(rp.holes.iter().cloned());
    z_slices.push(PartSlice {
        at: 0.0,
        inset: 0.0,
        loops: core_loops,
        fill_rule: SliceFillRule::NonZero,
    });

    let steps = (half_depth / 2.2).round().clamp(7.0, 14.0) as usize;
    let mut level_field = vec![0.0_f32; nx * ny];
    for k in 1..steps {
        let angle = (k as f32 / steps as f32) * FRAC_PI_2;
        let z_level = half_depth * angle.sin();
        let rz = z_level / eff_scale;
        let rz2 = rz * rz;

        for iy in 0..ny {
            let y = y0 + iy as f32 * step;
            for ix in 0..nx {
                let idx = iy * nx + ix;
                if sd[idx] <= 0.0 {
                    level_field[idx] = sd[idx];
                    continue;
                }
                let x = x0 + ix as f32 * step;
                let (r, off) = match kind {
                    VolumePartKind::RevolveY => (profile.radius_at(y), x - profile.axis),
                    VolumePartKind::RevolveX => (profile.radius_at(x), y - profile.axis),
                    VolumePartKind::Inflate => (0.0, 0.0),
                };
                let val = (r * r - off * off - rz2) / (2.0 * r.max(0.5));
                level_field[idx] = val.min(sd[idx]);
            }
        }

        let loops = extract_level_contours(&level_field, nx, ny, x0, y0, step, step, 0.0);
        if loops.is_empty() {
            continue;
        }
        let inset = half_depth
            - (half_depth * half_depth - z_level * z_level)
                .max(0.0)
                .sqrt();
        z_slices.push(PartSlice {
            at: z_level,
            inset,
            loops: loops.clone(),
            fill_rule: SliceFillRule::EvenOdd,
        });
        z_slices.push(PartSlice {
            at: -z_level,
            inset,
            loops,
            fill_rule: SliceFillRule::EvenOdd,
        });
    }

    let x_slices = build_x_slices(&heights, nx, ny, x0, y0, step, &rp.bounds);
    let y_slices = build_y_slices(&heights, nx, ny, x0, y0, step, &rp.bounds);

    VolumePart {
        kind,
        bounds: rp.bounds,
        half_depth,
        axis: profile.axis,
        outline: rp.outline,
        holes: rp.holes,
        z_slices,
        x_slices,
        y_slices,
        depth_scale: eff_scale,
        profile: Some(profile),
        grid_x0: x0,
        grid_y0: y0,
        grid_step: step,
        grid_nx: nx,
        grid_ny: ny,
        heights,
    }
}

fn build_inflate_part(rp: RawPart, depth_scale: f32) -> VolumePart {
    let (x0, y0, step, nx, ny) = part_grid_params(&rp.bounds);
    let (sd, max_sd) = sample_part_signed_distance(&rp.outline, &rp.holes, x0, y0, step, nx, ny);

    let thickness = (2.0 * max_sd).max(3.0);
    let long_side = rp.bounds.width().max(rp.bounds.height());
    let full_depth = (0.82 * thickness.max((0.42 * long_side).min(2.35 * thickness)))
        .clamp(4.5, 32.0)
        * depth_scale;
    let half_depth = (full_depth * 0.5).clamp(2.2, 20.0);

    // Elliptical edge fillet parameters: smooth rounded bevel without sharp slab corners.
    let rxy = max_sd.min(half_depth) * 0.90;
    let rz = half_depth * 0.85;
    let flat = (half_depth - rz).max(0.0);

    let height_from_sd = |d: f32| -> f32 {
        if d <= 0.0 {
            return 0.0;
        }
        if rxy <= 1e-4 || d >= rxy {
            return half_depth;
        }
        let k = 1.0 - d / rxy;
        flat + (1.0 - k * k).max(0.0).sqrt() * rz
    };

    let inset_from_z = |z_level: f32| -> f32 {
        if z_level <= flat || rz <= 1e-4 {
            return 0.0;
        }
        let s = ((z_level - flat) / rz).clamp(0.0, 1.0);
        rxy * (1.0 - (1.0 - s * s).max(0.0).sqrt())
    };

    let mut heights = vec![0.0_f32; nx * ny];
    for i in 0..(nx * ny) {
        if sd[i] > 0.0 {
            heights[i] = height_from_sd(sd[i]);
        }
    }

    // Build Z-slice stack: core outline + flat shoulders + angle-spaced filleted levels.
    let mut z_slices = Vec::new();
    let mut core_loops = Vec::with_capacity(1 + rp.holes.len());
    core_loops.push(rp.outline.clone());
    core_loops.extend(rp.holes.iter().cloned());

    z_slices.push(PartSlice {
        at: 0.0,
        inset: 0.0,
        loops: core_loops.clone(),
        fill_rule: SliceFillRule::NonZero,
    });

    if flat > 0.55 {
        z_slices.push(PartSlice {
            at: flat,
            inset: 0.0,
            loops: core_loops.clone(),
            fill_rule: SliceFillRule::NonZero,
        });
        z_slices.push(PartSlice {
            at: -flat,
            inset: 0.0,
            loops: core_loops,
            fill_rule: SliceFillRule::NonZero,
        });
    }

    let base_steps = (rz / 1.35).round().clamp(6.0, 11.0) as usize;
    let steps = if max_sd < 6.0 {
        base_steps.max(8)
    } else {
        base_steps
    };

    for k in 1..steps {
        let angle = (k as f32 / steps as f32) * FRAC_PI_2;
        let z_level = flat + rz * angle.sin();
        let inset = inset_from_z(z_level).max(0.08);
        let loops = extract_level_contours(&sd, nx, ny, x0, y0, step, step, inset);
        if loops.is_empty() {
            continue;
        }
        z_slices.push(PartSlice {
            at: z_level,
            inset,
            loops: loops.clone(),
            fill_rule: SliceFillRule::EvenOdd,
        });
        z_slices.push(PartSlice {
            at: -z_level,
            inset,
            loops,
            fill_rule: SliceFillRule::EvenOdd,
        });
    }

    let x_slices = build_x_slices(&heights, nx, ny, x0, y0, step, &rp.bounds);
    let y_slices = build_y_slices(&heights, nx, ny, x0, y0, step, &rp.bounds);

    VolumePart {
        kind: VolumePartKind::Inflate,
        bounds: rp.bounds,
        half_depth,
        axis: 0.0,
        outline: rp.outline,
        holes: rp.holes,
        z_slices,
        x_slices,
        y_slices,
        depth_scale,
        profile: None,
        grid_x0: x0,
        grid_y0: y0,
        grid_step: step,
        grid_nx: nx,
        grid_ny: ny,
        heights,
    }
}

/// Builds side-view `(z, y)` cross-section slabs along `X` using per-slab maximum height
/// so rotated side silhouettes fuse smoothly with zero teeth or gaps.
fn build_x_slices(
    heights: &[f32],
    nx: usize,
    ny: usize,
    x0: f32,
    y0: f32,
    step: f32,
    bounds: &Bounds2D,
) -> Vec<PartSlice> {
    let ix_min =
        (((bounds.min_x - x0) / step).floor() as isize).clamp(0, (nx - 1) as isize) as usize;
    let ix_max =
        (((bounds.max_x - x0) / step).ceil() as isize).clamp(0, (nx - 1) as isize) as usize;
    if ix_max <= ix_min {
        return Vec::new();
    }
    let span = ix_max - ix_min + 1;
    let slab_w = (span / 28).max(1);
    let mut slices = Vec::with_capacity((span / slab_w) + 2);
    let mut col_h = vec![0.0_f32; ny];

    let mut ix = ix_min;
    while ix <= ix_max {
        let end = (ix + slab_w).min(ix_max + 1);
        for iy in 0..ny {
            let mut m = 0.0_f32;
            for cx in ix..end {
                let h = heights[iy * nx + cx];
                if h > m {
                    m = h;
                }
            }
            col_h[iy] = m;
        }

        let loops = extract_profile_loops(&col_h, y0, step, false);
        if !loops.is_empty() {
            let x_at = x0 + ((ix + end - 1) as f32 * 0.5) * step;
            slices.push(PartSlice {
                at: x_at,
                inset: 0.0,
                loops,
                fill_rule: SliceFillRule::EvenOdd,
            });
        }
        ix = end;
    }

    slices
}

/// Builds top/bottom-view `(x, z)` cross-section slabs along `Y` using per-slab maximum
/// height so steep pitch views (`|pitch| > 45°`) stay solid and gap-free.
fn build_y_slices(
    heights: &[f32],
    nx: usize,
    ny: usize,
    x0: f32,
    y0: f32,
    step: f32,
    bounds: &Bounds2D,
) -> Vec<PartSlice> {
    let iy_min =
        (((bounds.min_y - y0) / step).floor() as isize).clamp(0, (ny - 1) as isize) as usize;
    let iy_max =
        (((bounds.max_y - y0) / step).ceil() as isize).clamp(0, (ny - 1) as isize) as usize;
    if iy_max <= iy_min {
        return Vec::new();
    }
    let span = iy_max - iy_min + 1;
    let slab_h = (span / 28).max(1);
    let mut slices = Vec::with_capacity((span / slab_h) + 2);
    let mut row_h = vec![0.0_f32; nx];

    let mut iy = iy_min;
    while iy <= iy_max {
        let end = (iy + slab_h).min(iy_max + 1);
        for ix in 0..nx {
            let mut m = 0.0_f32;
            for cy in iy..end {
                let h = heights[cy * nx + ix];
                if h > m {
                    m = h;
                }
            }
            row_h[ix] = m;
        }

        let loops = extract_profile_loops(&row_h, x0, step, true);
        if !loops.is_empty() {
            let y_at = y0 + ((iy + end - 1) as f32 * 0.5) * step;
            slices.push(PartSlice {
                at: y_at,
                inset: 0.0,
                loops,
                fill_rule: SliceFillRule::EvenOdd,
            });
        }
        iy = end;
    }

    slices
}

/// Converts a 1D symmetric height profile `h[i] >= 0` into closed mirrored loops:
/// - `xy_order == false`: loops in `(z, coord)` (used by `x_slices`: `(z, y)`)
/// - `xy_order == true`: loops in `(coord, z)` (used by `y_slices`: `(x, z)`)
fn extract_profile_loops(profile: &[f32], origin: f32, step: f32, xy_order: bool) -> Vec<Vec<Pt>> {
    let n = profile.len();
    let mut loops = Vec::new();
    let mut i = 0_usize;

    let mk = |coord: f32, z: f32| -> Pt { if xy_order { [coord, z] } else { [z, coord] } };

    while i < n {
        if profile[i] <= 0.08 {
            i += 1;
            continue;
        }
        let start = i;
        while i < n && profile[i] > 0.08 {
            i += 1;
        }
        let end = i; // exclusive

        let coord_start = if start > 0 {
            origin + (start as f32 - 0.5) * step
        } else {
            origin + start as f32 * step
        };
        let coord_end = if end < n {
            origin + (end as f32 - 0.5) * step
        } else {
            origin + (end - 1) as f32 * step
        };

        let mut pts = Vec::with_capacity((end - start) * 2 + 2);
        pts.push(mk(coord_start, 0.0));
        for (offset, &val) in profile[start..end].iter().enumerate() {
            let c = origin + (start + offset) as f32 * step;
            pts.push(mk(c, val));
        }
        pts.push(mk(coord_end, 0.0));
        for (offset, &val) in profile[start..end].iter().enumerate().rev() {
            let c = origin + (start + offset) as f32 * step;
            pts.push(mk(c, -val));
        }

        let simplified = simplify_closed_loop(&pts, 0.20);
        if simplified.len() >= 3 && signed_area(&simplified).abs() > 0.25 {
            loops.push(simplified);
        }
    }

    loops
}

fn single_poly_edge_distance(poly: &[Pt], x: f32, y: f32) -> f32 {
    let n = poly.len();
    if n < 2 {
        return f32::INFINITY;
    }
    let mut best = f32::INFINITY;
    for i in 0..n {
        let d2 = seg_dist_sq(x, y, poly[i], poly[(i + 1) % n]);
        if d2 < best {
            best = d2;
        }
    }
    best.sqrt()
}

fn polygon_probe_point(poly: &[Pt]) -> Pt {
    if poly.is_empty() {
        return [0.0, 0.0];
    }
    let inv = 1.0 / poly.len() as f32;
    let cx = poly.iter().map(|p| p[0]).sum::<f32>() * inv;
    let cy = poly.iter().map(|p| p[1]).sum::<f32>() * inv;
    if poly_winding(poly, cx, cy) != 0 {
        return [cx, cy];
    }
    let b = polygons_bounds(std::slice::from_ref(&poly.to_vec()));
    let my = (b.min_y + b.max_y) * 0.5;
    let mut xs = Vec::new();
    horizontal_crossings(poly, my, &mut xs);
    if xs.len() >= 2 {
        [(xs[0] + xs[1]) * 0.5, my]
    } else {
        poly[0]
    }
}

fn compute_eye_plane(
    parts: &[VolumePart],
    polygons: &[Vec<Pt>],
    eyes: BotSilhouetteEyes,
    shape: EyeShape,
    fallback_depth: f32,
    bounds: &Bounds2D,
) -> EyePlane {
    let half_sep = eyes.spacing * 0.5;
    let left_pt = [eyes.x - half_sep, eyes.y];
    let right_pt = [eyes.x + half_sep, eyes.y];

    let mut host_part = 0_usize;
    let mut best_score = -1.0_f32;
    for (idx, part) in parts.iter().enumerate() {
        let score =
            part.height_at(left_pt[0], left_pt[1]) + part.height_at(right_pt[0], right_pt[1]);
        if score > best_score {
            best_score = score;
            host_part = idx;
        }
    }

    let (left, right, min_clearance) = if let Some(host) = parts.get(host_part) {
        let (lz, ldx, ldy) = host.surface_tangent(left_pt[0], left_pt[1]);
        let (rz, rdx, rdy) = host.surface_tangent(right_pt[0], right_pt[1]);
        let cl = host
            .clearance_at(left_pt[0], left_pt[1])
            .min(host.clearance_at(right_pt[0], right_pt[1]));
        (
            EyeAnchor {
                x: left_pt[0],
                y: left_pt[1],
                z: lz.max(1.0),
                dzdx: ldx,
                dzdy: ldy,
            },
            EyeAnchor {
                x: right_pt[0],
                y: right_pt[1],
                z: rz.max(1.0),
                dzdx: rdx,
                dzdy: rdy,
            },
            cl,
        )
    } else {
        let cl = edge_distance(polygons, left_pt[0], left_pt[1]).min(edge_distance(
            polygons,
            right_pt[0],
            right_pt[1],
        ));
        (
            EyeAnchor {
                x: left_pt[0],
                y: left_pt[1],
                z: fallback_depth,
                dzdx: 0.0,
                dzdy: 0.0,
            },
            EyeAnchor {
                x: right_pt[0],
                y: right_pt[1],
                z: fallback_depth,
                dzdx: 0.0,
                dzdy: 0.0,
            },
            cl,
        )
    };

    let surface_z = (left.z + right.z) * 0.5;
    let slope_x = (left.dzdx + right.dzdx) * 0.5;
    let slope_y = (left.dzdy + right.dzdy) * 0.5;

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
        slope_x,
        slope_y,
        gaze_range: [gaze_x, gaze_y],
        host_part,
        left,
        right,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_silhouette(id: &str) -> BotSilhouetteSpec {
        BotSilhouetteSpec {
            id: id.to_owned(),
            name: id.to_owned(),
            body_path: "M 30 30 L 70 30 L 70 70 L 30 70 Z".to_owned(),
            eyes: BotSilhouetteEyes::default(),
        }
    }

    fn cache_key(id: &str) -> VolumeCacheKey {
        let spec = test_silhouette(id);
        VolumeCacheKey {
            id: spec.id.clone(),
            body_path: spec.body_path,
            eye_shape: eye_shape_for_silhouette_id(&spec.id),
            eye_x_bits: spec.eyes.x.to_bits(),
            eye_y_bits: spec.eyes.y.to_bits(),
            eye_spacing_bits: spec.eyes.spacing.to_bits(),
            eye_scale_bits: spec.eyes.scale.to_bits(),
            depth_bits: DEFAULT_AVATAR_DEPTH.to_bits(),
        }
    }

    #[test]
    fn volume_lru_cache_evicts_only_least_recently_used_entry() {
        let template = Arc::new(build_volume(
            &test_silhouette("template"),
            DEFAULT_AVATAR_DEPTH,
        ));
        let mut cache = VolumeLruCache::new(MAX_CACHE_ENTRIES);
        let mut inserted = Vec::with_capacity(MAX_CACHE_ENTRIES);

        for i in 0..MAX_CACHE_ENTRIES {
            let key = cache_key(&format!("lru-unit-{i}"));
            let vol = Arc::new((*template).clone());
            let stored = cache.insert(key, Arc::clone(&vol));
            assert!(Arc::ptr_eq(&stored, &vol));
            inserted.push(stored);
        }
        assert_eq!(cache.len(), MAX_CACHE_ENTRIES);
        assert_eq!(cache.order.len(), MAX_CACHE_ENTRIES);

        // Touch entry 0 so entry 1 becomes the least-recently-used key.
        let hot_hit = cache
            .get(&cache_key("lru-unit-0"))
            .expect("entry 0 must be cached");
        assert!(Arc::ptr_eq(&hot_hit, &inserted[0]));

        // Inserting one more entry evicts only entry 1; entry 0 and entries 2.. survive.
        let overflow_vol = Arc::new((*template).clone());
        let stored_overflow =
            cache.insert(cache_key("lru-unit-overflow"), Arc::clone(&overflow_vol));
        assert!(Arc::ptr_eq(&stored_overflow, &overflow_vol));
        assert_eq!(cache.len(), MAX_CACHE_ENTRIES);
        assert_eq!(cache.order.len(), MAX_CACHE_ENTRIES);

        assert!(
            cache.get(&cache_key("lru-unit-1")).is_none(),
            "least-recently-used entry 1 must be evicted"
        );
        let hot_after = cache
            .get(&cache_key("lru-unit-0"))
            .expect("hot entry 0 must survive overflow");
        assert!(Arc::ptr_eq(&hot_after, &inserted[0]));
        let neighbor_after = cache
            .get(&cache_key("lru-unit-2"))
            .expect("entry 2 must survive single-entry eviction");
        assert!(Arc::ptr_eq(&neighbor_after, &inserted[2]));

        // Concurrent duplicate insert returns the existing Arc and refreshes recency without eviction.
        let duplicate_vol = Arc::new((*template).clone());
        let deduped = cache.insert(cache_key("lru-unit-3"), duplicate_vol);
        assert!(Arc::ptr_eq(&deduped, &inserted[3]));
        assert_eq!(cache.len(), MAX_CACHE_ENTRIES);
        assert_eq!(cache.order.len(), MAX_CACHE_ENTRIES);
    }

    #[test]
    fn get_or_build_volume_retains_hot_entries_past_cache_capacity() {
        let cold_spec = test_silhouette("test-volume-lru-cold");
        let hot_spec = test_silhouette("test-volume-lru-hot");
        let warm_spec = test_silhouette("test-volume-lru-warm");

        let cold_v1 = get_or_build_volume(&cold_spec, DEFAULT_AVATAR_DEPTH);
        let hot_v1 = get_or_build_volume(&hot_spec, DEFAULT_AVATAR_DEPTH);
        let warm_v1 = get_or_build_volume(&warm_spec, DEFAULT_AVATAR_DEPTH);

        for i in 0..(MAX_CACHE_ENTRIES - 2) {
            let filler = test_silhouette(&format!("test-volume-lru-filler-{i}"));
            let _ = get_or_build_volume(&filler, DEFAULT_AVATAR_DEPTH);
            if i == MAX_CACHE_ENTRIES / 2 {
                // Keep hot_spec and warm_spec refreshed well within capacity.
                assert!(Arc::ptr_eq(
                    &hot_v1,
                    &get_or_build_volume(&hot_spec, DEFAULT_AVATAR_DEPTH)
                ));
                assert!(Arc::ptr_eq(
                    &warm_v1,
                    &get_or_build_volume(&warm_spec, DEFAULT_AVATAR_DEPTH)
                ));
            }
        }

        // Refresh hot_spec and warm_spec right before overflowing the cache.
        assert!(Arc::ptr_eq(
            &hot_v1,
            &get_or_build_volume(&hot_spec, DEFAULT_AVATAR_DEPTH)
        ));
        assert!(Arc::ptr_eq(
            &warm_v1,
            &get_or_build_volume(&warm_spec, DEFAULT_AVATAR_DEPTH)
        ));

        // Exceed MAX_CACHE_ENTRIES with new entries; hot entries must keep the same Arc
        // while the untouched cold entry has been evicted and rebuilt.
        let overflow_spec = test_silhouette("test-volume-lru-overflow");
        let _ = get_or_build_volume(&overflow_spec, DEFAULT_AVATAR_DEPTH);

        let hot_after = get_or_build_volume(&hot_spec, DEFAULT_AVATAR_DEPTH);
        let warm_after = get_or_build_volume(&warm_spec, DEFAULT_AVATAR_DEPTH);
        assert!(
            Arc::ptr_eq(&hot_v1, &hot_after),
            "hot cached AvatarVolume must survive cache overflow"
        );
        assert!(
            Arc::ptr_eq(&warm_v1, &warm_after),
            "warm cached AvatarVolume must survive cache overflow"
        );

        let cold_rebuilt = get_or_build_volume(&cold_spec, DEFAULT_AVATAR_DEPTH);
        assert!(
            !Arc::ptr_eq(&cold_v1, &cold_rebuilt),
            "least-recently-used AvatarVolume must be evicted once capacity is exceeded"
        );
    }

    #[test]
    fn get_or_build_volume_recovers_from_poisoned_cache_mutex() {
        let _ = std::thread::spawn(|| {
            let _guard = volume_cache()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            panic!("poison avatar volume cache");
        })
        .join();
        assert!(volume_cache().is_poisoned());

        let spec = test_silhouette("test-volume-poison-recovery");
        let first = get_or_build_volume(&spec, DEFAULT_AVATAR_DEPTH);
        let second = get_or_build_volume(&spec, DEFAULT_AVATAR_DEPTH);
        assert!(
            Arc::ptr_eq(&first, &second),
            "get_or_build_volume must recover from a poisoned cache mutex and reuse cached Arc"
        );
    }
}
