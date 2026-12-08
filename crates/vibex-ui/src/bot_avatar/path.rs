//! SVG path parsing, curve flattening, non-zero winding tests, distance queries,
//! and marching-squares contour extraction for volumetric avatar geometry.

use std::f32::consts::{PI, TAU};

/// 2D point in the normalized `0..100` avatar viewBox.
pub type Pt = [f32; 2];

/// Axis-aligned bounding box in viewBox coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bounds2D {
    pub min_x: f32,
    pub min_y: f32,
    pub max_x: f32,
    pub max_y: f32,
}

impl Bounds2D {
    pub fn empty() -> Self {
        Self {
            min_x: f32::INFINITY,
            min_y: f32::INFINITY,
            max_x: f32::NEG_INFINITY,
            max_y: f32::NEG_INFINITY,
        }
    }

    pub fn is_valid(&self) -> bool {
        self.min_x.is_finite()
            && self.min_y.is_finite()
            && self.max_x.is_finite()
            && self.max_y.is_finite()
            && self.max_x >= self.min_x
            && self.max_y >= self.min_y
    }

    pub fn width(&self) -> f32 {
        (self.max_x - self.min_x).max(0.0)
    }

    pub fn height(&self) -> f32 {
        (self.max_y - self.min_y).max(0.0)
    }

    pub fn center(&self) -> Pt {
        [
            (self.min_x + self.max_x) * 0.5,
            (self.min_y + self.max_y) * 0.5,
        ]
    }

    pub fn expand_point(&mut self, p: Pt) {
        self.min_x = self.min_x.min(p[0]);
        self.min_y = self.min_y.min(p[1]);
        self.max_x = self.max_x.max(p[0]);
        self.max_y = self.max_y.max(p[1]);
    }

    pub fn expand_bounds(&mut self, other: &Bounds2D) {
        if other.is_valid() {
            self.min_x = self.min_x.min(other.min_x);
            self.min_y = self.min_y.min(other.min_y);
            self.max_x = self.max_x.max(other.max_x);
            self.max_y = self.max_y.max(other.max_y);
        }
    }
}

/// Parses an SVG path data string into closed flattened polygons.
pub fn parse_svg_path_to_polygons(d: &str) -> Result<Vec<Vec<Pt>>, String> {
    if d.trim().is_empty() {
        return Err("SVG path is empty".to_string());
    }
    if d.len() > 32 * 1024 {
        return Err("SVG path exceeds 32 KiB limit".to_string());
    }
    if d.contains('<') || d.contains('>') {
        return Err("SVG path must contain path commands only, not markup".to_string());
    }

    let mut scanner = PathScanner::new(d);
    let mut polys: Vec<Vec<Pt>> = Vec::new();
    let mut current: Vec<Pt> = Vec::new();

    let mut cx = 0.0_f32;
    let mut cy = 0.0_f32;
    let mut sx = 0.0_f32;
    let mut sy = 0.0_f32;
    let mut last_cubic_ctrl: Option<Pt> = None;
    let mut last_quad_ctrl: Option<Pt> = None;
    let mut cmd: Option<u8> = None;

    while scanner.skip_ws_and_commas() {
        if let Some(next_cmd) = scanner.peek_command() {
            scanner.pos += 1;
            cmd = Some(next_cmd);
        } else if cmd.is_none() {
            return Err(format!("Unexpected token at byte {}", scanner.pos));
        }

        let active = cmd.ok_or_else(|| "Missing path command".to_string())?;
        match active {
            b'M' | b'm' => {
                let x = scanner.read_number()?;
                let y = scanner.read_number()?;
                finish_subpath(&mut polys, &mut current);
                if active == b'm' {
                    cx += x;
                    cy += y;
                } else {
                    cx = x;
                    cy = y;
                }
                sx = cx;
                sy = cy;
                current.push([cx, cy]);
                last_cubic_ctrl = None;
                last_quad_ctrl = None;
                // Subsequent coordinate pairs after M/m are treated as implicit L/l.
                cmd = Some(if active == b'm' { b'l' } else { b'L' });
            }
            b'L' | b'l' => {
                let x = scanner.read_number()?;
                let y = scanner.read_number()?;
                if active == b'l' {
                    cx += x;
                    cy += y;
                } else {
                    cx = x;
                    cy = y;
                }
                push_unique(&mut current, [cx, cy]);
                last_cubic_ctrl = None;
                last_quad_ctrl = None;
            }
            b'H' | b'h' => {
                let x = scanner.read_number()?;
                cx = if active == b'h' { cx + x } else { x };
                push_unique(&mut current, [cx, cy]);
                last_cubic_ctrl = None;
                last_quad_ctrl = None;
            }
            b'V' | b'v' => {
                let y = scanner.read_number()?;
                cy = if active == b'v' { cy + y } else { y };
                push_unique(&mut current, [cx, cy]);
                last_cubic_ctrl = None;
                last_quad_ctrl = None;
            }
            b'C' | b'c' => {
                let x1 = scanner.read_number()?;
                let y1 = scanner.read_number()?;
                let x2 = scanner.read_number()?;
                let y2 = scanner.read_number()?;
                let x = scanner.read_number()?;
                let y = scanner.read_number()?;
                let (p1, p2, p3) = if active == b'c' {
                    ([cx + x1, cy + y1], [cx + x2, cy + y2], [cx + x, cy + y])
                } else {
                    ([x1, y1], [x2, y2], [x, y])
                };
                flatten_cubic([cx, cy], p1, p2, p3, &mut current);
                cx = p3[0];
                cy = p3[1];
                last_cubic_ctrl = Some(p2);
                last_quad_ctrl = None;
            }
            b'S' | b's' => {
                let x2 = scanner.read_number()?;
                let y2 = scanner.read_number()?;
                let x = scanner.read_number()?;
                let y = scanner.read_number()?;
                let p1 = match last_cubic_ctrl {
                    Some(prev) => [2.0 * cx - prev[0], 2.0 * cy - prev[1]],
                    None => [cx, cy],
                };
                let (p2, p3) = if active == b's' {
                    ([cx + x2, cy + y2], [cx + x, cy + y])
                } else {
                    ([x2, y2], [x, y])
                };
                flatten_cubic([cx, cy], p1, p2, p3, &mut current);
                cx = p3[0];
                cy = p3[1];
                last_cubic_ctrl = Some(p2);
                last_quad_ctrl = None;
            }
            b'Q' | b'q' => {
                let x1 = scanner.read_number()?;
                let y1 = scanner.read_number()?;
                let x = scanner.read_number()?;
                let y = scanner.read_number()?;
                let (p1, p2) = if active == b'q' {
                    ([cx + x1, cy + y1], [cx + x, cy + y])
                } else {
                    ([x1, y1], [x, y])
                };
                flatten_quad([cx, cy], p1, p2, &mut current);
                cx = p2[0];
                cy = p2[1];
                last_quad_ctrl = Some(p1);
                last_cubic_ctrl = None;
            }
            b'T' | b't' => {
                let x = scanner.read_number()?;
                let y = scanner.read_number()?;
                let p1 = match last_quad_ctrl {
                    Some(prev) => [2.0 * cx - prev[0], 2.0 * cy - prev[1]],
                    None => [cx, cy],
                };
                let p2 = if active == b't' {
                    [cx + x, cy + y]
                } else {
                    [x, y]
                };
                flatten_quad([cx, cy], p1, p2, &mut current);
                cx = p2[0];
                cy = p2[1];
                last_quad_ctrl = Some(p1);
                last_cubic_ctrl = None;
            }
            b'A' | b'a' => {
                let rx = scanner.read_number()?;
                let ry = scanner.read_number()?;
                let rot_deg = scanner.read_number()?;
                let large_arc = scanner.read_flag()?;
                let sweep = scanner.read_flag()?;
                let x = scanner.read_number()?;
                let y = scanner.read_number()?;
                let end = if active == b'a' {
                    [cx + x, cy + y]
                } else {
                    [x, y]
                };
                flatten_arc(
                    [cx, cy],
                    rx,
                    ry,
                    rot_deg,
                    large_arc,
                    sweep,
                    end,
                    &mut current,
                );
                cx = end[0];
                cy = end[1];
                last_cubic_ctrl = None;
                last_quad_ctrl = None;
            }
            b'Z' | b'z' => {
                finish_subpath(&mut polys, &mut current);
                cx = sx;
                cy = sy;
                last_cubic_ctrl = None;
                last_quad_ctrl = None;
                cmd = None;
            }
            other => {
                return Err(format!("Unsupported SVG path command '{}'", other as char));
            }
        }
    }

    finish_subpath(&mut polys, &mut current);
    if polys.is_empty() {
        return Err("SVG path produced no closed polygons".to_string());
    }
    Ok(polys)
}

fn push_unique(poly: &mut Vec<Pt>, p: Pt) {
    if !p[0].is_finite() || !p[1].is_finite() {
        return;
    }
    if let Some(last) = poly.last() {
        let dx = p[0] - last[0];
        let dy = p[1] - last[1];
        if dx * dx + dy * dy < 1e-6 {
            return;
        }
    }
    poly.push(p);
}

fn finish_subpath(polys: &mut Vec<Vec<Pt>>, current: &mut Vec<Pt>) {
    if current.len() >= 2 {
        let first = current[0];
        let last = current[current.len() - 1];
        let dx = first[0] - last[0];
        let dy = first[1] - last[1];
        if dx * dx + dy * dy < 1e-6 {
            current.pop();
        }
    }
    if current.len() >= 3 {
        polys.push(std::mem::take(current));
    } else {
        current.clear();
    }
}

fn flatten_cubic(p0: Pt, p1: Pt, p2: Pt, p3: Pt, out: &mut Vec<Pt>) {
    let chord = dist(p0, p3);
    let net = dist(p0, p1) + dist(p1, p2) + dist(p2, p3);
    let steps = ((net * 0.45).ceil() as usize).clamp(4, 28);
    let steps = if (net - chord) < 0.05 { 2 } else { steps };
    for i in 1..=steps {
        let t = i as f32 / steps as f32;
        let u = 1.0 - t;
        let x = u * u * u * p0[0]
            + 3.0 * u * u * t * p1[0]
            + 3.0 * u * t * t * p2[0]
            + t * t * t * p3[0];
        let y = u * u * u * p0[1]
            + 3.0 * u * u * t * p1[1]
            + 3.0 * u * t * t * p2[1]
            + t * t * t * p3[1];
        push_unique(out, [x, y]);
    }
}

fn flatten_quad(p0: Pt, p1: Pt, p2: Pt, out: &mut Vec<Pt>) {
    let net = dist(p0, p1) + dist(p1, p2);
    let steps = ((net * 0.45).ceil() as usize).clamp(4, 24);
    for i in 1..=steps {
        let t = i as f32 / steps as f32;
        let u = 1.0 - t;
        let x = u * u * p0[0] + 2.0 * u * t * p1[0] + t * t * p2[0];
        let y = u * u * p0[1] + 2.0 * u * t * p1[1] + t * t * p2[1];
        push_unique(out, [x, y]);
    }
}

#[allow(clippy::too_many_arguments)]
fn flatten_arc(
    p0: Pt,
    rx_in: f32,
    ry_in: f32,
    rot_deg: f32,
    large_arc: bool,
    sweep: bool,
    p1: Pt,
    out: &mut Vec<Pt>,
) {
    let mut rx = rx_in.abs();
    let mut ry = ry_in.abs();
    if rx < 1e-5 || ry < 1e-5 || dist(p0, p1) < 1e-5 {
        push_unique(out, p1);
        return;
    }

    let phi = rot_deg.to_radians();
    let cos_phi = phi.cos();
    let sin_phi = phi.sin();

    let dx2 = (p0[0] - p1[0]) * 0.5;
    let dy2 = (p0[1] - p1[1]) * 0.5;
    let x1p = cos_phi * dx2 + sin_phi * dy2;
    let y1p = -sin_phi * dx2 + cos_phi * dy2;

    let lambda = (x1p * x1p) / (rx * rx) + (y1p * y1p) / (ry * ry);
    if lambda > 1.0 {
        let s = lambda.sqrt();
        rx *= s;
        ry *= s;
    }

    let rx2 = rx * rx;
    let ry2 = ry * ry;
    let num = (rx2 * ry2 - rx2 * y1p * y1p - ry2 * x1p * x1p).max(0.0);
    let den = (rx2 * y1p * y1p + ry2 * x1p * x1p).max(1e-9);
    let sign = if large_arc == sweep { -1.0 } else { 1.0 };
    let coef = sign * (num / den).sqrt();
    let cxp = coef * (rx * y1p / ry);
    let cyp = coef * (-ry * x1p / rx);

    let cx = cos_phi * cxp - sin_phi * cyp + (p0[0] + p1[0]) * 0.5;
    let cy = sin_phi * cxp + cos_phi * cyp + (p0[1] + p1[1]) * 0.5;

    let ux = (x1p - cxp) / rx;
    let uy = (y1p - cyp) / ry;
    let vx = (-x1p - cxp) / rx;
    let vy = (-y1p - cyp) / ry;

    let theta1 = vec_angle(1.0, 0.0, ux, uy);
    let mut dtheta = vec_angle(ux, uy, vx, vy);
    if !sweep && dtheta > 0.0 {
        dtheta -= TAU;
    } else if sweep && dtheta < 0.0 {
        dtheta += TAU;
    }

    let steps = ((dtheta.abs() / (PI / 14.0)).ceil() as usize).clamp(4, 48);
    for i in 1..=steps {
        let a = theta1 + dtheta * (i as f32 / steps as f32);
        let ca = a.cos();
        let sa = a.sin();
        let x = cx + cos_phi * rx * ca - sin_phi * ry * sa;
        let y = cy + sin_phi * rx * ca + cos_phi * ry * sa;
        push_unique(out, [x, y]);
    }
}

fn vec_angle(ux: f32, uy: f32, vx: f32, vy: f32) -> f32 {
    let dot = ux * vx + uy * vy;
    let len = ((ux * ux + uy * uy) * (vx * vx + vy * vy)).sqrt().max(1e-9);
    let ang = (dot / len).clamp(-1.0, 1.0).acos();
    if ux * vy - uy * vx < 0.0 { -ang } else { ang }
}

struct PathScanner<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> PathScanner<'a> {
    fn new(s: &'a str) -> Self {
        Self {
            bytes: s.as_bytes(),
            pos: 0,
        }
    }

    fn skip_ws_and_commas(&mut self) -> bool {
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b.is_ascii_whitespace() || b == b',' {
                self.pos += 1;
            } else {
                break;
            }
        }
        self.pos < self.bytes.len()
    }

    fn peek_command(&self) -> Option<u8> {
        self.bytes
            .get(self.pos)
            .copied()
            .filter(|b| b.is_ascii_alphabetic())
    }

    fn read_flag(&mut self) -> Result<bool, String> {
        if !self.skip_ws_and_commas() {
            return Err("Unexpected end of SVG path reading arc flag".to_string());
        }
        match self.bytes[self.pos] {
            b'0' => {
                self.pos += 1;
                Ok(false)
            }
            b'1' => {
                self.pos += 1;
                Ok(true)
            }
            other => Err(format!(
                "Invalid arc flag '{}' at byte {}",
                other as char, self.pos
            )),
        }
    }

    fn read_number(&mut self) -> Result<f32, String> {
        if !self.skip_ws_and_commas() {
            return Err("Unexpected end of SVG path reading number".to_string());
        }
        let start = self.pos;
        if self.pos < self.bytes.len() && matches!(self.bytes[self.pos], b'+' | b'-') {
            self.pos += 1;
        }
        let mut saw_digit = false;
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
            saw_digit = true;
            self.pos += 1;
        }
        if self.pos < self.bytes.len() && self.bytes[self.pos] == b'.' {
            self.pos += 1;
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                saw_digit = true;
                self.pos += 1;
            }
        }
        if !saw_digit {
            return Err(format!("Expected number at byte {}", start));
        }
        if self.pos < self.bytes.len() && matches!(self.bytes[self.pos], b'e' | b'E') {
            let exp_pos = self.pos;
            self.pos += 1;
            if self.pos < self.bytes.len() && matches!(self.bytes[self.pos], b'+' | b'-') {
                self.pos += 1;
            }
            let mut exp_digits = false;
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                exp_digits = true;
                self.pos += 1;
            }
            if !exp_digits {
                self.pos = exp_pos;
            }
        }
        let slice = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| "Invalid UTF-8 in path number".to_string())?;
        let val = slice
            .parse::<f32>()
            .map_err(|_| format!("Invalid number '{slice}' at byte {start}"))?;
        if !val.is_finite() {
            return Err(format!("Non-finite number at byte {start}"));
        }
        Ok(val)
    }
}

#[inline]
pub fn dist(a: Pt, b: Pt) -> f32 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    (dx * dx + dy * dy).sqrt()
}

/// Signed shoelace area of a closed polygon.
pub fn signed_area(poly: &[Pt]) -> f32 {
    if poly.len() < 3 {
        return 0.0;
    }
    let mut sum = 0.0_f32;
    let n = poly.len();
    for i in 0..n {
        let a = poly[i];
        let b = poly[(i + 1) % n];
        sum += a[0] * b[1] - b[0] * a[1];
    }
    sum * 0.5
}

pub fn polygons_bounds(polys: &[Vec<Pt>]) -> Bounds2D {
    let mut b = Bounds2D::empty();
    for poly in polys {
        for &p in poly {
            b.expand_point(p);
        }
    }
    b
}

/// Winding number of point `(x, y)` relative to a single closed polygon.
pub fn poly_winding(poly: &[Pt], x: f32, y: f32) -> i32 {
    if poly.len() < 3 {
        return 0;
    }
    let mut wn = 0_i32;
    let n = poly.len();
    for i in 0..n {
        let a = poly[i];
        let b = poly[(i + 1) % n];
        if a[1] <= y {
            if b[1] > y && is_left(a, b, [x, y]) > 0.0 {
                wn += 1;
            }
        } else if b[1] <= y && is_left(a, b, [x, y]) < 0.0 {
            wn -= 1;
        }
    }
    wn
}

#[inline]
fn is_left(a: Pt, b: Pt, p: Pt) -> f32 {
    (b[0] - a[0]) * (p[1] - a[1]) - (p[0] - a[0]) * (b[1] - a[1])
}

/// Non-zero fill rule containment test across a collection of subpaths.
pub fn is_inside_nonzero(polys: &[Vec<Pt>], x: f32, y: f32) -> bool {
    let mut wn = 0_i32;
    for poly in polys {
        wn += poly_winding(poly, x, y);
    }
    wn != 0
}

/// Squared distance from point `(px, py)` to segment `a -> b`.
#[inline]
pub fn seg_dist_sq(px: f32, py: f32, a: Pt, b: Pt) -> f32 {
    let abx = b[0] - a[0];
    let aby = b[1] - a[1];
    let apx = px - a[0];
    let apy = py - a[1];
    let len2 = abx * abx + aby * aby;
    if len2 <= 1e-12 {
        return apx * apx + apy * apy;
    }
    let t = ((apx * abx + apy * aby) / len2).clamp(0.0, 1.0);
    let dx = px - (a[0] + t * abx);
    let dy = py - (a[1] + t * aby);
    dx * dx + dy * dy
}

/// Unsigned distance from `(x, y)` to the nearest boundary edge of `polys`.
pub fn edge_distance(polys: &[Vec<Pt>], x: f32, y: f32) -> f32 {
    let mut best = f32::INFINITY;
    for poly in polys {
        let n = poly.len();
        for i in 0..n {
            let d2 = seg_dist_sq(x, y, poly[i], poly[(i + 1) % n]);
            if d2 < best {
                best = d2;
            }
        }
    }
    best.sqrt()
}

/// Positive inward distance to the silhouette boundary, or `0.0` outside.
pub fn inside_distance(polys: &[Vec<Pt>], x: f32, y: f32) -> f32 {
    if is_inside_nonzero(polys, x, y) {
        edge_distance(polys, x, y)
    } else {
        0.0
    }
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
