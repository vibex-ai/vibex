//! SVG path parsing, curve flattening, non-zero winding tests, distance queries,
//! and marching-squares contour extraction for volumetric avatar geometry.
//!
//! Core SVG path parsing and 2D polygon geometry live in
//! `vibex_core::bot::silhouette` so the runtime can validate Bot-authored
//! silhouettes without depending on `vibex-ui`.

use std::collections::HashMap;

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
    while out.ends_with('0') {
        out.pop();
    }
    if out.ends_with('.') {
        out.pop();
    }
}

/// Extracts closed level-set contour loops (`field(x, y) >= level`) from a
/// regular 2D scalar grid using marching squares, followed by Ramer-Douglas-Peucker
/// simplification for smooth, compact cross-section slices.
#[allow(clippy::too_many_arguments)]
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
        .map(|loop_pts| simplify_closed_loop(&loop_pts, 0.24))
        .filter(|loop_pts| loop_pts.len() >= 3 && signed_area(loop_pts).abs() > 0.25)
        .collect()
}

#[inline]
fn quant_key(p: Pt) -> (i32, i32) {
    ((p[0] * 100.0).round() as i32, (p[1] * 100.0).round() as i32)
}

fn stitch_segments(segments: Vec<(Pt, Pt)>) -> Vec<Vec<Pt>> {
    if segments.is_empty() {
        return Vec::new();
    }

    let mut adjacency: HashMap<(i32, i32), Vec<(usize, bool)>> =
        HashMap::with_capacity(segments.len() * 2);
    for (idx, &(a, b)) in segments.iter().enumerate() {
        adjacency
            .entry(quant_key(a))
            .or_default()
            .push((idx, false));
        adjacency.entry(quant_key(b)).or_default().push((idx, true));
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

            let key = quant_key(tail);
            let mut best_next: Option<(usize, bool, f32)> = None;
            for dx in -1..=1 {
                for dy in -1..=1 {
                    if let Some(bucket) = adjacency.get(&(key.0 + dx, key.1 + dy)) {
                        for &(i, from_b) in bucket {
                            if used[i] {
                                continue;
                            }
                            let ep = if from_b { segments[i].1 } else { segments[i].0 };
                            let d = dist_sq(tail, ep);
                            if d <= eps2 && best_next.is_none_or(|(_, _, bd)| d < bd) {
                                best_next = Some((i, from_b, d));
                            }
                        }
                    }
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

/// Simplifies a closed polygon via Ramer-Douglas-Peucker while preserving smooth
/// silhouette curvature and sharp corners.
pub fn simplify_closed_loop(pts: &[Pt], tolerance: f32) -> Vec<Pt> {
    let n = pts.len();
    if n <= 6 {
        return pts.to_vec();
    }

    // Split the closed loop across the two farthest vertices so RDP has stable anchors.
    let mut best_idx = 1_usize;
    let mut best_d2 = -1.0_f32;
    for (i, &p) in pts.iter().enumerate().skip(1) {
        let d2 = dist_sq(pts[0], p);
        if d2 > best_d2 {
            best_d2 = d2;
            best_idx = i;
        }
    }
    if best_d2 < 1e-4 {
        return pts.to_vec();
    }

    let tol2 = tolerance * tolerance;
    let mut keep = vec![false; n];
    keep[0] = true;
    keep[best_idx] = true;

    let mut half_a: Vec<usize> = (0..=best_idx).collect();
    rdp_mark(pts, &half_a, tol2, &mut keep);
    half_a.clear();

    let mut half_b: Vec<usize> = (best_idx..n).collect();
    half_b.push(0);
    rdp_mark(pts, &half_b, tol2, &mut keep);

    let out: Vec<Pt> = pts
        .iter()
        .enumerate()
        .filter_map(|(i, &p)| keep[i].then_some(p))
        .collect();
    if out.len() < 3 { pts.to_vec() } else { out }
}

fn rdp_mark(pts: &[Pt], indices: &[usize], tol2: f32, keep: &mut [bool]) {
    let mut stack: Vec<(usize, usize)> = vec![(0, indices.len() - 1)];
    while let Some((lo, hi)) = stack.pop() {
        if hi <= lo + 1 {
            continue;
        }
        let a = pts[indices[lo]];
        let b = pts[indices[hi]];
        let mut max_d2 = -1.0_f32;
        let mut max_pos = lo;
        for pos in (lo + 1)..hi {
            let p = pts[indices[pos]];
            let d2 = seg_dist_sq(p[0], p[1], a, b);
            if d2 > max_d2 {
                max_d2 = d2;
                max_pos = pos;
            }
        }
        if max_d2 > tol2 {
            keep[indices[max_pos]] = true;
            stack.push((lo, max_pos));
            stack.push((max_pos, hi));
        }
    }
}
