//! SVG path parsing, curve flattening, non-zero winding tests, distance queries,
//! and marching-squares contour extraction for volumetric avatar geometry.
//!
//! Core SVG path parsing and 2D polygon geometry live in
//! `vibex_core::bot::silhouette` so the runtime can validate Bot-authored
//! silhouettes without depending on `vibex-ui`.

pub use vibex_core::bot::silhouette::{
    Bounds2D, Pt, edge_distance, inside_distance, is_inside_nonzero, parse_svg_path_to_polygons,
    poly_winding, polygons_bounds, seg_dist_sq, signed_area,
};

fn push_unique(poly: &mut Vec<Pt>, p: Pt) {
    if let Some(last) = poly.last() {
        let dx = last[0] - p[0];
        let dy = last[1] - p[1];
        if dx * dx + dy * dy < 1e-6 {
            return;
        }
    }
    poly.push(p);
}

/// Serializes closed polygons into a compact rounded SVG path string.
pub fn loops_to_svg_path(loops: &[Vec<Pt>]) -> String {
    let mut out = String::new();
    for poly in loops {
        if poly.len() < 3 {
            continue;
        }
        for (i, p) in poly.iter().enumerate() {
            if i == 0 {
                out.push('M');
            } else {
                out.push('L');
            }
            push_coord(&mut out, p[0]);
            out.push(' ');
            push_coord(&mut out, p[1]);
        }
        out.push('Z');
    }
    out
}

fn push_coord(out: &mut String, v: f32) {
    let r = (v * 100.0).round() / 100.0;
    let r = if r == 0.0 { 0.0 } else { r };
    use std::fmt::Write as _;
    let _ = write!(out, "{r:.2}");
    // Trim trailing zeroes for compactness
    while out.ends_with('0') {
        out.pop();
    }
    if out.ends_with('.') {
        out.pop();
    }
}

/// Extracts closed level-set contour loops (`field(x, y) >= level`) from a
/// regular 2D scalar grid using marching squares, followed by mild vertex
/// simplification for smooth, compact cross-section slices.
pub fn extract_level_contours(
    field: &[f32],
    nx: usize,
    ny: usize,
    x0: f32,
    y0: f32,
    step_x: f32,
    step_y: f32,
    level: f32,
) -> Vec<Vec<Pt>> {
    if nx < 2 || ny < 2 || field.len() < nx * ny {
        return Vec::new();
    }

    let mut segments: Vec<(Pt, Pt)> = Vec::new();
    let sample = |ix: usize, iy: usize| field[iy * nx + ix];

    let interp = |a: Pt, b: Pt, va: f32, vb: f32| -> Pt {
        let denom = vb - va;
        let t = if denom.abs() < 1e-6 {
            0.5
        } else {
            ((level - va) / denom).clamp(0.0, 1.0)
        };
        [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
    };

    for iy in 0..(ny - 1) {
        let y_top = y0 + iy as f32 * step_y;
        let y_bot = y_top + step_y;
        for ix in 0..(nx - 1) {
            let x_left = x0 + ix as f32 * step_x;
            let x_right = x_left + step_x;

            let v0 = sample(ix, iy); // top-left
            let v1 = sample(ix + 1, iy); // top-right
            let v2 = sample(ix + 1, iy + 1); // bottom-right
            let v3 = sample(ix, iy + 1); // bottom-left

            let mut mask = 0_u8;
            if v0 >= level {
                mask |= 1;
            }
            if v1 >= level {
                mask |= 2;
            }
            if v2 >= level {
                mask |= 4;
            }
            if v3 >= level {
                mask |= 8;
            }
            if mask == 0 || mask == 15 {
                continue;
            }

            let p0 = [x_left, y_top];
            let p1 = [x_right, y_top];
            let p2 = [x_right, y_bot];
            let p3 = [x_left, y_bot];

            let top = || interp(p0, p1, v0, v1);
            let right = || interp(p1, p2, v1, v2);
            let bottom = || interp(p3, p2, v3, v2);
            let left = || interp(p0, p3, v0, v3);

            match mask {
                1 => segments.push((left(), top())),
                2 => segments.push((top(), right())),
                3 => segments.push((left(), right())),
                4 => segments.push((right(), bottom())),
                5 => {
                    let avg = 0.25 * (v0 + v1 + v2 + v3);
                    if avg >= level {
                        segments.push((left(), bottom()));
                        segments.push((top(), right()));
                    } else {
                        segments.push((left(), top()));
                        segments.push((right(), bottom()));
                    }
                }
                6 => segments.push((top(), bottom())),
                7 => segments.push((left(), bottom())),
                8 => segments.push((bottom(), left())),
                9 => segments.push((bottom(), top())),
                10 => {
                    let avg = 0.25 * (v0 + v1 + v2 + v3);
                    if avg >= level {
                        segments.push((top(), left()));
                        segments.push((bottom(), right()));
                    } else {
                        segments.push((top(), right()));
                        segments.push((bottom(), left()));
                    }
                }
                11 => segments.push((bottom(), right())),
                12 => segments.push((right(), left())),
                13 => segments.push((right(), top())),
                14 => segments.push((top(), left())),
                _ => {}
            }
        }
    }

    stitch_segments(segments)
        .into_iter()
        .map(|loop_pts| simplify_closed_loop(&loop_pts, 0.22))
        .filter(|loop_pts| loop_pts.len() >= 3 && signed_area(loop_pts).abs() > 0.25)
        .collect()
}

fn stitch_segments(segments: Vec<(Pt, Pt)>) -> Vec<Vec<Pt>> {
    if segments.is_empty() {
        return Vec::new();
    }
    let eps2 = 1e-3_f32;
    let mut used = vec![false; segments.len()];
    let mut loops = Vec::new();

    for start_idx in 0..segments.len() {
        if used[start_idx] {
            continue;
        }
        used[start_idx] = true;
        let (a, b) = segments[start_idx];
        let mut chain = vec![a, b];

        loop {
            let head = chain[0];
            let tail = chain[chain.len() - 1];
            if dist_sq(head, tail) <= eps2 && chain.len() >= 4 {
                chain.pop();
                break;
            }

            let mut best_next: Option<(usize, bool, f32)> = None;
            for (i, &(sa, sb)) in segments.iter().enumerate() {
                if used[i] {
                    continue;
                }
                let d_a = dist_sq(tail, sa);
                if d_a <= eps2 && best_next.is_none_or(|(_, _, bd)| d_a < bd) {
                    best_next = Some((i, false, d_a));
                }
                let d_b = dist_sq(tail, sb);
                if d_b <= eps2 && best_next.is_none_or(|(_, _, bd)| d_b < bd) {
                    best_next = Some((i, true, d_b));
                }
            }

            if let Some((idx, flip, _)) = best_next {
                used[idx] = true;
                let next_pt = if flip {
                    segments[idx].0
                } else {
                    segments[idx].1
                };
                push_unique(&mut chain, next_pt);
            } else {
                break;
            }
        }

        if chain.len() >= 3 {
            loops.push(chain);
        }
    }

    loops
}

#[inline]
fn dist_sq(a: Pt, b: Pt) -> f32 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    dx * dx + dy * dy
}

/// Simplifies a closed polygon via collinearity + Douglas-Peucker pass.
pub fn simplify_closed_loop(pts: &[Pt], tolerance: f32) -> Vec<Pt> {
    if pts.len() <= 4 {
        return pts.to_vec();
    }
    let tol2 = tolerance * tolerance;
    let mut out = Vec::with_capacity(pts.len());
    let n = pts.len();
    for i in 0..n {
        let prev = pts[(i + n - 1) % n];
        let curr = pts[i];
        let next = pts[(i + 1) % n];
        if seg_dist_sq(curr[0], curr[1], prev, next) > tol2 * 0.35 || out.is_empty() {
            out.push(curr);
        }
    }
    if out.len() < 3 { pts.to_vec() } else { out }
}
