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

/// Normalized avatar viewBox width & height.
pub const AVATAR_VIEWBOX_SIZE: f32 = 100.0;
/// Base eye circle half-width at `scale = 1.0`.
pub const BASE_EYE_RADIUS: f32 = 4.2;
/// Minimum required distance from each eye center to the silhouette boundary.
pub const MIN_EYE_EDGE_CLEARANCE: f32 = 4.5;

/// Result of validating a [`super::BotSilhouetteSpec`].
#[derive(Debug, Clone)]
pub struct ValidatedSilhouette {
    pub spec: super::BotSilhouetteSpec,
    pub polygons: Vec<Vec<Pt>>,
    pub bounds: Bounds2D,
    pub net_area: f32,
}

/// Validates silhouette metadata, SVG path geometry, bounds, and eye clearance.
pub fn validate_silhouette(
    spec: &super::BotSilhouetteSpec,
) -> Result<ValidatedSilhouette, Vec<String>> {
    let mut errors = Vec::new();

    let id = spec.id.trim();
    if id.is_empty() || id.len() > 64 {
        errors.push("Silhouette id must be 1..=64 characters.".to_string());
    } else if !id
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
    {
        errors.push("Silhouette id must use lowercase letters, digits, '-' or '_'.".to_string());
    }

    let name = spec.name.trim();
    if name.is_empty() || name.len() > 64 {
        errors.push("Silhouette name must be 1..=64 characters.".to_string());
    }

    let eyes = spec.eyes;
    if !eyes.x.is_finite()
        || !eyes.y.is_finite()
        || !eyes.spacing.is_finite()
        || !eyes.scale.is_finite()
    {
        errors.push("Eye coordinates, spacing, and scale must be finite numbers.".to_string());
    }
    if !(4.0..=52.0).contains(&eyes.spacing) {
        errors.push(format!(
            "Eye spacing ({:.1}) must be within 4..=52.",
            eyes.spacing
        ));
    }
    if !(0.4..=2.2).contains(&eyes.scale) {
        errors.push(format!(
            "Eye scale ({:.2}) must be within 0.4..=2.2.",
            eyes.scale
        ));
    }

    let polygons = match parse_svg_path_to_polygons(&spec.body_path) {
        Ok(polys) => polys,
        Err(err) => {
            errors.push(err);
            return Err(errors);
        }
    };

    let bounds = polygons_bounds(&polygons);
    if !bounds.is_valid() {
        errors.push("Silhouette path has invalid bounds.".to_string());
        return Err(errors);
    }

    if bounds.min_x < -4.0
        || bounds.min_y < -4.0
        || bounds.max_x > AVATAR_VIEWBOX_SIZE + 4.0
        || bounds.max_y > AVATAR_VIEWBOX_SIZE + 4.0
    {
        errors.push(format!(
            "Silhouette bounds ({:.1},{:.1})..({:.1},{:.1}) exceed the 0..100 viewBox.",
            bounds.min_x, bounds.min_y, bounds.max_x, bounds.max_y
        ));
    }

    if bounds.width() < 20.0 || bounds.height() < 20.0 {
        errors.push("Silhouette is too small (minimum width and height is 20 units).".to_string());
    }

    let net_area: f32 = polygons.iter().map(|p| signed_area(p)).sum();
    if net_area.abs() < 250.0 {
        errors.push("Silhouette enclosed area is too small.".to_string());
    }

    let half_sep = eyes.spacing * 0.5;
    let left_eye = [eyes.x - half_sep, eyes.y];
    let right_eye = [eyes.x + half_sep, eyes.y];
    let required_clearance = (BASE_EYE_RADIUS * eyes.scale * 0.85).max(MIN_EYE_EDGE_CLEARANCE);

    for (label, pt) in [("left", left_eye), ("right", right_eye)] {
        if !is_inside_nonzero(&polygons, pt[0], pt[1]) {
            errors.push(format!(
                "The {label} eye ({:.1}, {:.1}) lies outside the silhouette body.",
                pt[0], pt[1]
            ));
        } else {
            let clearance = multi_subpath_eye_clearance(&polygons, pt[0], pt[1]);
            if clearance < required_clearance {
                errors.push(format!(
                    "The {label} eye ({:.1}, {:.1}) is too close to the outline ({clearance:.1} < {required_clearance:.1}).",
                    pt[0], pt[1]
                ));
            }
        }
    }

    if !errors.is_empty() {
        return Err(errors);
    }

    Ok(ValidatedSilhouette {
        spec: super::BotSilhouetteSpec {
            id: id.to_string(),
            name: name.to_string(),
            body_path: spec.body_path.trim().to_string(),
            eyes,
        },
        polygons,
        bounds,
        net_area: net_area.abs(),
    })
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

/// Computes an eye's inward clearance to the outer silhouette boundary and any
/// cutout holes without penalizing internal overlap seams between filled subpaths.
fn multi_subpath_eye_clearance(polygons: &[Vec<Pt>], x: f32, y: f32) -> f32 {
    if polygons.len() <= 1 {
        return edge_distance(polygons, x, y);
    }

    let areas: Vec<f32> = polygons.iter().map(|p| signed_area(p)).collect();
    let dominant_sign = areas
        .iter()
        .copied()
        .max_by(|a, b| a.abs().total_cmp(&b.abs()))
        .unwrap_or(1.0)
        .signum();

    let mut outlines: Vec<&[Pt]> = Vec::new();
    let mut hole_candidates: Vec<&[Pt]> = Vec::new();
    for (poly, &area) in polygons.iter().zip(areas.iter()) {
        if area.abs() < 1e-3 {
            continue;
        }
        if area.signum() == dominant_sign {
            outlines.push(poly);
        } else {
            hole_candidates.push(poly);
        }
    }

    let mut holes: Vec<&[Pt]> = Vec::new();
    for cand in hole_candidates {
        let probe = polygon_probe_point(cand);
        let enclosed = outlines
            .iter()
            .any(|o| poly_winding(o, probe[0], probe[1]) != 0);
        if enclosed {
            holes.push(cand);
        } else {
            outlines.push(cand);
        }
    }

    let mut best_outline = 0.0_f32;
    let mut found_containing = false;
    for outline in &outlines {
        if poly_winding(outline, x, y) != 0 {
            let d = single_poly_edge_distance(outline, x, y);
            if !found_containing || d > best_outline {
                best_outline = d;
                found_containing = true;
            }
        }
    }
    if !found_containing {
        return edge_distance(polygons, x, y);
    }

    let mut min_hole = f32::INFINITY;
    for hole in &holes {
        let d = single_poly_edge_distance(hole, x, y);
        if d < min_hole {
            min_hole = d;
        }
    }
    best_outline.min(min_hole)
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
    // Fallback: horizontal midpoint of the first crossing pair at bbox vertical center.
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for p in poly {
        min_y = min_y.min(p[1]);
        max_y = max_y.max(p[1]);
    }
    let my = (min_y + max_y) * 0.5;
    let mut xs = Vec::new();
    let n = poly.len();
    for i in 0..n {
        let a = poly[i];
        let b = poly[(i + 1) % n];
        if (a[1] <= my && b[1] > my) || (b[1] <= my && a[1] > my) {
            let t = (my - a[1]) / (b[1] - a[1]);
            xs.push(a[0] + t * (b[0] - a[0]));
        }
    }
    xs.sort_by(|a, b| a.total_cmp(b));
    if xs.len() >= 2 {
        [(xs[0] + xs[1]) * 0.5, my]
    } else {
        poly[0]
    }
}
