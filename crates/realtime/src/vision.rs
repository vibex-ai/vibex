//! Change-gated visual frame scheduler and outbound human-pointer compositor.
//!
//! Draws high-contrast cursor markers, fading `1.5 s` motion trails, `>= 350 ms`
//! dwell rings, `<= 1.2 s` click ripples, and `Alt/Option` dashed circle boxes
//! strictly onto outbound JPEG frames sent to the Live Cortex (never onto the
//! user's physical display).

use std::collections::VecDeque;
use std::io::Cursor;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use base64::Engine as _;
use image::codecs::jpeg::JpegEncoder;
use image::{Rgb, RgbImage, imageops};
use vibex_core::{BotLiveCaptureScope, ComputerRect, ComputerScreenshot};

use crate::backend::EncodedVisualFrame;
use crate::error::{RealtimeError, RealtimeResult};

/// Default maximum long edge in pixels for outbound frames.
pub const DEFAULT_MAX_FRAME_EDGE_PX: u32 = 1_280;
/// Default JPEG quality (`72–80` per spec).
pub const DEFAULT_JPEG_QUALITY: u8 = 76;
/// Default perceptual change ratio threshold (`>= 1%` changed grid cells).
pub const DEFAULT_DIFF_THRESHOLD: f32 = 0.01;
/// Active cadence interval (speaking or moving pointer): 1.5 FPS (~667 ms, up to 2 FPS = 500 ms).
pub const ACTIVE_CADENCE_MS: i64 = 500;
/// Idle cadence interval: 0.2 FPS (5000 ms).
pub const IDLE_CADENCE_MS: i64 = 5_000;
/// Motion trail retention window (1.5 s).
pub const POINTER_TRAIL_WINDOW_MS: i64 = 1_500;
/// Recent physical click ripple display window (1.2 s).
pub const CLICK_RIPPLE_WINDOW_MS: i64 = 1_200;

/// Raw RGB frame captured from the desktop or virtual display before downscaling & compositing.
#[derive(Debug, Clone)]
pub struct RawRgbFrame {
    pub width: u32,
    pub height: u32,
    /// Tightly packed RGB24 bytes (`width * height * 3`).
    pub rgb: Vec<u8>,
    /// Logical desktop rectangle represented by this frame (used to map desktop pointer coordinates).
    pub logical_bounds: ComputerRect,
    pub captured_at_ms: i64,
}

impl RawRgbFrame {
    pub fn from_encoded_image(
        bytes: &[u8],
        logical_bounds: ComputerRect,
        captured_at_ms: i64,
    ) -> RealtimeResult<Self> {
        let img = image::load_from_memory(bytes)
            .map_err(|e| RealtimeError::Internal(format!("failed to decode capture image: {e}")))?
            .to_rgb8();
        let (width, height) = img.dimensions();
        Ok(Self {
            width,
            height,
            rgb: img.into_raw(),
            logical_bounds,
            captured_at_ms,
        })
    }
}

/// Overlay markers composited onto an outbound visual frame.
#[derive(Debug, Clone, Default)]
pub struct PointerOverlayState {
    /// Latest logical desktop cursor position.
    pub cursor: Option<(f64, f64)>,
    /// Chronological recent pointer trail points `(x, y, timestamp_ms)` within last `1.5 s`.
    pub trail: Vec<(f64, f64, i64)>,
    /// Active dwell anchor point when cursor paused `>= 350 ms`.
    pub dwell_point: Option<(f64, f64)>,
    /// Most recent physical click `(x, y, timestamp_ms)` shown if `<= 1.2 s` old.
    pub recent_click: Option<(f64, f64, i64)>,
    /// Active or just-released `Alt/Option` circle region in logical desktop coordinates.
    pub circle_box: Option<ComputerRect>,
}

/// Configuration for [`FrameScheduler`].
#[derive(Debug, Clone, Copy)]
pub struct FrameSchedulerConfig {
    pub max_edge_px: u32,
    pub jpeg_quality: u8,
    pub diff_threshold: f32,
    pub active_interval_ms: i64,
    pub idle_interval_ms: i64,
}

impl Default for FrameSchedulerConfig {
    fn default() -> Self {
        Self {
            max_edge_px: DEFAULT_MAX_FRAME_EDGE_PX,
            jpeg_quality: DEFAULT_JPEG_QUALITY,
            diff_threshold: DEFAULT_DIFF_THRESHOLD,
            active_interval_ms: ACTIVE_CADENCE_MS,
            idle_interval_ms: IDLE_CADENCE_MS,
        }
    }
}

/// Perceptual change-gated frame scheduler with adaptive active/idle cadence.
#[derive(Debug)]
pub struct FrameScheduler {
    config: FrameSchedulerConfig,
    last_sent_at_ms: Option<i64>,
    last_thumb: Option<Vec<u8>>,
}

impl Default for FrameScheduler {
    fn default() -> Self {
        Self::new(FrameSchedulerConfig::default())
    }
}

impl FrameScheduler {
    pub fn new(config: FrameSchedulerConfig) -> Self {
        Self {
            config,
            last_sent_at_ms: None,
            last_thumb: None,
        }
    }

    /// Evaluates whether `frame` should be sent now, composites `overlay` markers,
    /// downscales to `max_edge_px`, and encodes JPEG bytes.
    ///
    /// Returns `Ok(None)` when the frame is gated out by cadence or below diff threshold.
    pub fn maybe_prepare_frame(
        &mut self,
        frame: &RawRgbFrame,
        overlay: &PointerOverlayState,
        active_interaction: bool,
        force_send: bool,
    ) -> RealtimeResult<Option<EncodedVisualFrame>> {
        if frame.width == 0 || frame.height == 0 {
            return Ok(None);
        }
        let img =
            RgbImage::from_raw(frame.width, frame.height, frame.rgb.clone()).ok_or_else(|| {
                RealtimeError::Internal("raw RGB frame byte length mismatch".to_string())
            })?;

        let thumb = build_luma_thumbnail(&img, 32, 18);
        let diff_ratio = self
            .last_thumb
            .as_deref()
            .map(|prev| thumbnail_diff_ratio(prev, &thumb))
            .unwrap_or(1.0);

        if !force_send && let Some(last_ms) = self.last_sent_at_ms {
            let elapsed = frame.captured_at_ms.saturating_sub(last_ms);
            let min_interval = if active_interaction {
                self.config.active_interval_ms
            } else {
                self.config.idle_interval_ms
            };
            if elapsed < min_interval {
                return Ok(None);
            }
            let pointer_hint_present = overlay.dwell_point.is_some()
                || overlay.circle_box.is_some()
                || overlay.recent_click.is_some_and(|(_, _, ts)| {
                    frame.captured_at_ms.saturating_sub(ts) <= CLICK_RIPPLE_WINDOW_MS
                });
            if diff_ratio < self.config.diff_threshold && !pointer_hint_present {
                return Ok(None);
            }
        }

        let mut resized = downscale_max_edge(&img, self.config.max_edge_px);
        PointerCompositor::draw(
            &mut resized,
            frame.logical_bounds,
            overlay,
            frame.captured_at_ms,
        );

        let fingerprint = fnv1a_64(&thumb);
        let jpeg_bytes = encode_jpeg(&resized, self.config.jpeg_quality)?;
        let (width, height) = resized.dimensions();

        self.last_sent_at_ms = Some(frame.captured_at_ms);
        self.last_thumb = Some(thumb);

        Ok(Some(EncodedVisualFrame {
            jpeg_bytes,
            width,
            height,
            captured_at_ms: frame.captured_at_ms,
            fingerprint,
            crop_bounds: None,
        }))
    }

    /// Produces a crisp cropped JPEG for a user-circled region (`CircleRegion` fast-path).
    pub fn prepare_region_crop(
        &self,
        frame: &RawRgbFrame,
        region: ComputerRect,
    ) -> RealtimeResult<EncodedVisualFrame> {
        let img =
            RgbImage::from_raw(frame.width, frame.height, frame.rgb.clone()).ok_or_else(|| {
                RealtimeError::Internal("raw RGB frame byte length mismatch".to_string())
            })?;
        let (x0, y0) = map_logical_to_pixel(
            region.x,
            region.y,
            frame.logical_bounds,
            frame.width,
            frame.height,
        );
        let (x1, y1) = map_logical_to_pixel(
            region.x + region.width,
            region.y + region.height,
            frame.logical_bounds,
            frame.width,
            frame.height,
        );
        let left = x0.min(x1).clamp(0, frame.width.saturating_sub(1) as i32) as u32;
        let top = y0.min(y1).clamp(0, frame.height.saturating_sub(1) as i32) as u32;
        let right = x0.max(x1).clamp((left + 1) as i32, frame.width as i32) as u32;
        let bottom = y0.max(y1).clamp((top + 1) as i32, frame.height as i32) as u32;

        let crop_w = (right - left).max(1);
        let crop_h = (bottom - top).max(1);
        let cropped = imageops::crop_imm(&img, left, top, crop_w, crop_h).to_image();
        let resized = downscale_max_edge(&cropped, self.config.max_edge_px);
        let thumb = build_luma_thumbnail(&resized, 16, 16);
        let fingerprint = fnv1a_64(&thumb);
        let jpeg_bytes = encode_jpeg(&resized, self.config.jpeg_quality.max(80))?;
        let (width, height) = resized.dimensions();

        Ok(EncodedVisualFrame {
            jpeg_bytes,
            width,
            height,
            captured_at_ms: frame.captured_at_ms,
            fingerprint,
            crop_bounds: Some(region),
        })
    }
}

/// Pure-Rust raster compositor drawing pointer cues onto outbound RGB frames.
pub struct PointerCompositor;

impl PointerCompositor {
    pub fn draw(
        img: &mut RgbImage,
        logical_bounds: ComputerRect,
        overlay: &PointerOverlayState,
        now_ms: i64,
    ) {
        let (w, h) = img.dimensions();
        if w == 0 || h == 0 {
            return;
        }

        // 1. Fading 1.5 s motion trail.
        let recent_trail: Vec<(i32, i32, f32)> = overlay
            .trail
            .iter()
            .filter_map(|&(x, y, ts)| {
                let age = now_ms.saturating_sub(ts);
                if (0..=POINTER_TRAIL_WINDOW_MS).contains(&age) {
                    let (px, py) = map_logical_to_pixel(x, y, logical_bounds, w, h);
                    let alpha = 1.0 - (age as f32 / POINTER_TRAIL_WINDOW_MS as f32);
                    Some((px, py, alpha.clamp(0.15, 0.9)))
                } else {
                    None
                }
            })
            .collect();
        for pair in recent_trail.windows(2) {
            let (x0, y0, a0) = pair[0];
            let (x1, y1, a1) = pair[1];
            draw_line_blend(img, x0, y0, x1, y1, Rgb([255, 196, 0]), (a0 + a1) * 0.5);
        }

        // 2. Dashed highlight box for `Alt/Option` circle region.
        if let Some(rect) = overlay.circle_box {
            let (x0, y0) = map_logical_to_pixel(rect.x, rect.y, logical_bounds, w, h);
            let (x1, y1) = map_logical_to_pixel(
                rect.x + rect.width,
                rect.y + rect.height,
                logical_bounds,
                w,
                h,
            );
            draw_dashed_rect(
                img,
                x0.min(x1),
                y0.min(y1),
                x0.max(x1),
                y0.max(y1),
                Rgb([0, 212, 255]),
            );
        }

        // 3. Dwell ring (>= 350 ms pause).
        if let Some((dx, dy)) = overlay.dwell_point {
            let (px, py) = map_logical_to_pixel(dx, dy, logical_bounds, w, h);
            draw_circle_outline(img, px, py, 16, Rgb([0, 224, 160]), 0.9);
            draw_circle_outline(img, px, py, 17, Rgb([0, 224, 160]), 0.7);
        }

        // 4. Recent physical click ripple (<= 1.2 s).
        if let Some((cx, cy, ts)) = overlay.recent_click {
            let age = now_ms.saturating_sub(ts);
            if (0..=CLICK_RIPPLE_WINDOW_MS).contains(&age) {
                let (px, py) = map_logical_to_pixel(cx, cy, logical_bounds, w, h);
                let progress = age as f32 / CLICK_RIPPLE_WINDOW_MS as f32;
                let radius = (10.0 + progress * 18.0).round() as i32;
                let alpha = (1.0 - progress * 0.7).clamp(0.2, 0.95);
                draw_circle_outline(img, px, py, radius, Rgb([255, 72, 72]), alpha);
            }
        }

        // 5. High-contrast human cursor marker (white ring + bright amber center).
        if let Some((mx, my)) = overlay.cursor {
            let (px, py) = map_logical_to_pixel(mx, my, logical_bounds, w, h);
            draw_filled_circle(img, px, py, 7, Rgb([18, 18, 22]), 0.85);
            draw_filled_circle(img, px, py, 5, Rgb([255, 255, 255]), 0.95);
            draw_filled_circle(img, px, py, 3, Rgb([255, 92, 0]), 1.0);
        }
    }
}

fn map_logical_to_pixel(
    x: f64,
    y: f64,
    logical: ComputerRect,
    pixel_w: u32,
    pixel_h: u32,
) -> (i32, i32) {
    let lw = logical.width.max(1.0);
    let lh = logical.height.max(1.0);
    let nx = ((x - logical.x) / lw).clamp(0.0, 1.0);
    let ny = ((y - logical.y) / lh).clamp(0.0, 1.0);
    (
        (nx * (pixel_w.saturating_sub(1)) as f64).round() as i32,
        (ny * (pixel_h.saturating_sub(1)) as f64).round() as i32,
    )
}

fn downscale_max_edge(img: &RgbImage, max_edge: u32) -> RgbImage {
    let (w, h) = img.dimensions();
    let longest = w.max(h);
    if longest <= max_edge || max_edge == 0 {
        return img.clone();
    }
    let scale = f64::from(max_edge) / f64::from(longest);
    let new_w = ((f64::from(w) * scale).round() as u32).max(1);
    let new_h = ((f64::from(h) * scale).round() as u32).max(1);
    imageops::resize(img, new_w, new_h, imageops::FilterType::Triangle)
}

fn encode_jpeg(img: &RgbImage, quality: u8) -> RealtimeResult<Vec<u8>> {
    let mut out = Cursor::new(Vec::new());
    let mut encoder = JpegEncoder::new_with_quality(&mut out, quality.clamp(30, 95));
    encoder
        .encode_image(img)
        .map_err(|e| RealtimeError::Internal(format!("JPEG encode failed: {e}")))?;
    Ok(out.into_inner())
}

fn build_luma_thumbnail(img: &RgbImage, tw: u32, th: u32) -> Vec<u8> {
    let small = imageops::resize(img, tw, th, imageops::FilterType::Nearest);
    small
        .pixels()
        .map(|Rgb([r, g, b])| {
            ((u16::from(*r) * 77 + u16::from(*g) * 150 + u16::from(*b) * 29) >> 8) as u8
        })
        .collect()
}

fn thumbnail_diff_ratio(prev: &[u8], next: &[u8]) -> f32 {
    if prev.len() != next.len() || prev.is_empty() {
        return 1.0;
    }
    let changed = prev
        .iter()
        .zip(next.iter())
        .filter(|&(a, b)| a.abs_diff(*b) >= 10)
        .count();
    changed as f32 / prev.len() as f32
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn blend_pixel(img: &mut RgbImage, x: i32, y: i32, color: Rgb<u8>, alpha: f32) {
    let (w, h) = img.dimensions();
    if x < 0 || y < 0 || x >= w as i32 || y >= h as i32 {
        return;
    }
    let dst = img.get_pixel_mut(x as u32, y as u32);
    let inv = 1.0 - alpha;
    dst[0] = (f32::from(color[0]) * alpha + f32::from(dst[0]) * inv).round() as u8;
    dst[1] = (f32::from(color[1]) * alpha + f32::from(dst[1]) * inv).round() as u8;
    dst[2] = (f32::from(color[2]) * alpha + f32::from(dst[2]) * inv).round() as u8;
}

fn draw_filled_circle(
    img: &mut RgbImage,
    cx: i32,
    cy: i32,
    radius: i32,
    color: Rgb<u8>,
    alpha: f32,
) {
    let r2 = radius * radius;
    for dy in -radius..=radius {
        for dx in -radius..=radius {
            if dx * dx + dy * dy <= r2 {
                blend_pixel(img, cx + dx, cy + dy, color, alpha);
            }
        }
    }
}

fn draw_circle_outline(
    img: &mut RgbImage,
    cx: i32,
    cy: i32,
    radius: i32,
    color: Rgb<u8>,
    alpha: f32,
) {
    let inner2 = (radius - 1).max(0) * (radius - 1).max(0);
    let outer2 = (radius + 1) * (radius + 1);
    for dy in -(radius + 1)..=(radius + 1) {
        for dx in -(radius + 1)..=(radius + 1) {
            let d2 = dx * dx + dy * dy;
            if d2 >= inner2 && d2 <= outer2 {
                blend_pixel(img, cx + dx, cy + dy, color, alpha);
            }
        }
    }
}

fn draw_line_blend(
    img: &mut RgbImage,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    color: Rgb<u8>,
    alpha: f32,
) {
    let steps = (x1 - x0).abs().max((y1 - y0).abs()).max(1);
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let x = (x0 as f32 + (x1 - x0) as f32 * t).round() as i32;
        let y = (y0 as f32 + (y1 - y0) as f32 * t).round() as i32;
        blend_pixel(img, x, y, color, alpha);
        blend_pixel(img, x + 1, y, color, alpha * 0.7);
    }
}

fn draw_dashed_rect(img: &mut RgbImage, x0: i32, y0: i32, x1: i32, y1: i32, color: Rgb<u8>) {
    for x in x0..=x1 {
        if ((x - x0) / 6) % 2 == 0 {
            blend_pixel(img, x, y0, color, 0.95);
            blend_pixel(img, x, y0 + 1, color, 0.75);
            blend_pixel(img, x, y1, color, 0.95);
            blend_pixel(img, x, y1 - 1, color, 0.75);
        }
    }
    for y in y0..=y1 {
        if ((y - y0) / 6) % 2 == 0 {
            blend_pixel(img, x0, y, color, 0.95);
            blend_pixel(img, x0 + 1, y, color, 0.75);
            blend_pixel(img, x1, y, color, 0.95);
            blend_pixel(img, x1 - 1, y, color, 0.75);
        }
    }
}

/// Decodes a base64-encoded [`ComputerScreenshot`] (PNG or JPEG) into a
/// [`RawRgbFrame`] with logical desktop bounds derived from `width / scale`
/// and `height / scale`.
pub fn decode_computer_screenshot(
    shot: &ComputerScreenshot,
    captured_at_ms: i64,
) -> RealtimeResult<RawRgbFrame> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(shot.base64.trim())
        .map_err(|e| RealtimeError::Internal(format!("invalid base64 screenshot payload: {e}")))?;
    let scale = if shot.scale.is_finite() && shot.scale > 0.0 {
        shot.scale
    } else {
        1.0
    };
    let logical_w = (f64::from(shot.width.max(1)) / scale).max(1.0);
    let logical_h = (f64::from(shot.height.max(1)) / scale).max(1.0);
    let bounds = ComputerRect {
        x: 0.0,
        y: 0.0,
        width: logical_w,
        height: logical_h,
    };
    RawRgbFrame::from_encoded_image(&bytes, bounds, captured_at_ms)
}

/// Pluggable visual frame capture source consumed by the runtime's
/// change-gated frame pump.
#[async_trait]
pub trait ScreenFrameSource: Send + Sync {
    async fn capture_frame(
        &self,
        scope: BotLiveCaptureScope,
        active_app: Option<&str>,
        active_window: Option<&str>,
    ) -> RealtimeResult<Option<RawRgbFrame>>;
}

/// No-op frame source for offline tests that do not exercise periodic capture.
#[derive(Debug, Default)]
pub struct NullScreenFrameSource;

#[async_trait]
impl ScreenFrameSource for NullScreenFrameSource {
    async fn capture_frame(
        &self,
        _scope: BotLiveCaptureScope,
        _active_app: Option<&str>,
        _active_window: Option<&str>,
    ) -> RealtimeResult<Option<RawRgbFrame>> {
        Ok(None)
    }
}

/// Deterministic queue-backed frame source for integration tests.
///
/// Pops queued frames FIFO; once the queue drains, keeps returning the last
/// frame (with updated capture timestamp) so tests can verify change-gating
/// suppresses static screens while allowing pointer cues or new frames through.
#[derive(Debug, Clone)]
pub struct SimulatedScreenFrameSource {
    queue: Arc<Mutex<VecDeque<RawRgbFrame>>>,
    last_frame: Arc<Mutex<Option<RawRgbFrame>>>,
}

impl SimulatedScreenFrameSource {
    pub fn new(initial: Vec<RawRgbFrame>) -> Self {
        Self {
            queue: Arc::new(Mutex::new(initial.into())),
            last_frame: Arc::new(Mutex::new(None)),
        }
    }

    pub fn push(&self, frame: RawRgbFrame) {
        self.queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push_back(frame);
    }
}

#[async_trait]
impl ScreenFrameSource for SimulatedScreenFrameSource {
    async fn capture_frame(
        &self,
        _scope: BotLiveCaptureScope,
        _active_app: Option<&str>,
        _active_window: Option<&str>,
    ) -> RealtimeResult<Option<RawRgbFrame>> {
        if let Some(next) = self
            .queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pop_front()
        {
            *self.last_frame.lock().unwrap_or_else(|e| e.into_inner()) = Some(next.clone());
            return Ok(Some(next));
        }
        let repeated = self
            .last_frame
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .map(|mut frame| {
                frame.captured_at_ms = vibex_core::unix_timestamp_ms();
                frame
            });
        Ok(repeated)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid_frame(w: u32, h: u32, rgb: [u8; 3], captured_at_ms: i64) -> RawRgbFrame {
        let mut buf = Vec::with_capacity((w * h * 3) as usize);
        for _ in 0..(w * h) {
            buf.extend_from_slice(&rgb);
        }
        RawRgbFrame {
            width: w,
            height: h,
            rgb: buf,
            logical_bounds: ComputerRect {
                x: 0.0,
                y: 0.0,
                width: 1920.0,
                height: 1080.0,
            },
            captured_at_ms,
        }
    }

    #[test]
    fn frame_scheduler_gates_unchanged_frames_downscales_and_composites_pointer() {
        let mut scheduler = FrameScheduler::default();
        let f1 = solid_frame(1920, 1080, [30, 30, 40], 1_000);
        let overlay = PointerOverlayState {
            cursor: Some((960.0, 540.0)),
            trail: vec![(900.0, 540.0, 800), (960.0, 540.0, 1_000)],
            dwell_point: Some((960.0, 540.0)),
            recent_click: Some((960.0, 540.0, 950)),
            circle_box: Some(ComputerRect {
                x: 800.0,
                y: 400.0,
                width: 300.0,
                height: 200.0,
            }),
        };

        // First frame always sends and downscales 1920x1080 -> 1280x720.
        let out1 = scheduler
            .maybe_prepare_frame(&f1, &overlay, true, false)
            .unwrap()
            .expect("first frame should send");
        assert_eq!(out1.width, 1280);
        assert_eq!(out1.height, 720);
        assert!(!out1.jpeg_bytes.is_empty());

        // 100 ms later: gated out by 500 ms active cadence.
        let f2 = solid_frame(1920, 1080, [200, 200, 200], 1_100);
        assert!(
            scheduler
                .maybe_prepare_frame(&f2, &PointerOverlayState::default(), true, false)
                .unwrap()
                .is_none()
        );

        // 600 ms later with identical pixels and no pointer cues: gated out by diff threshold.
        let f3 = solid_frame(1920, 1080, [30, 30, 40], 1_600);
        assert!(
            scheduler
                .maybe_prepare_frame(&f3, &PointerOverlayState::default(), true, false)
                .unwrap()
                .is_none()
        );

        // 600 ms later with changed pixels: emitted!
        let f4 = solid_frame(1920, 1080, [210, 210, 210], 1_600);
        let out4 = scheduler
            .maybe_prepare_frame(&f4, &PointerOverlayState::default(), true, false)
            .unwrap()
            .expect("changed frame should emit");
        assert_ne!(out4.fingerprint, out1.fingerprint);

        // Region crop fast-path produces bounded JPEG with crop_bounds preserved.
        let crop = scheduler
            .prepare_region_crop(
                &f4,
                ComputerRect {
                    x: 100.0,
                    y: 100.0,
                    width: 400.0,
                    height: 200.0,
                },
            )
            .unwrap();
        assert_eq!(crop.width, 400);
        assert_eq!(crop.height, 200);
        assert!(crop.crop_bounds.is_some());
    }

    #[test]
    fn decode_computer_screenshot_decodes_png_and_maps_hidpi_scale() {
        let mut img = RgbImage::new(64, 32);
        for p in img.pixels_mut() {
            *p = Rgb([20, 120, 220]);
        }
        let mut png_bytes = Vec::new();
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut Cursor::new(&mut png_bytes), image::ImageFormat::Png)
            .unwrap();
        let shot = ComputerScreenshot {
            mime_type: "image/png".to_string(),
            base64: base64::engine::general_purpose::STANDARD.encode(&png_bytes),
            width: 64,
            height: 32,
            scale: 2.0,
        };
        let raw = decode_computer_screenshot(&shot, 4_200).unwrap();
        assert_eq!(raw.width, 64);
        assert_eq!(raw.height, 32);
        assert_eq!(raw.logical_bounds.width, 32.0);
        assert_eq!(raw.logical_bounds.height, 16.0);
        assert_eq!(raw.captured_at_ms, 4_200);
    }

    #[test]
    fn static_screen_still_emits_when_recent_click_ripple_is_present() {
        let mut scheduler = FrameScheduler::default();
        let f1 = solid_frame(640, 360, [40, 40, 40], 1_000);
        let first = scheduler
            .maybe_prepare_frame(&f1, &PointerOverlayState::default(), true, false)
            .unwrap()
            .expect("first frame");

        // Identical screen 600 ms later WITH an active click ripple emits so the
        // Live Cortex sees the composited red ripple and cursor immediately!
        let f2 = solid_frame(640, 360, [40, 40, 40], 1_600);
        let click_overlay = PointerOverlayState {
            cursor: Some((320.0, 180.0)),
            trail: vec![(300.0, 180.0, 1_500), (320.0, 180.0, 1_600)],
            dwell_point: None,
            recent_click: Some((320.0, 180.0, 1_550)),
            circle_box: None,
        };
        let second = scheduler
            .maybe_prepare_frame(&f2, &click_overlay, true, false)
            .unwrap()
            .expect("click ripple must bypass static diff gate");
        assert_ne!(second.jpeg_bytes, first.jpeg_bytes);
    }
}
