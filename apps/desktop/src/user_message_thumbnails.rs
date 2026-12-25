//! Compact off-UI-thread thumbnails for user message image attachment tiles.
//!
//! User message image strips paint 64x64 logical-pixel squares. Passing a local
//! 4K JPEG path or raw `Arc<gpui::Image>` directly to `gpui::img()` decodes a
//! full 3840x2160 BGRA bitmap (~33 MiB each) into GPUI's unbounded
//! `loading_assets` cache and uploads full-resolution tiles into the GPU sprite
//! atlas without releasing them when a session is left or evicted.
//!
//! This module decodes and downscales attachment thumbnails off the UI thread
//! to a bounded HiDPI-sharp resolution (at most 256 px on the longest side,
//! preserving aspect ratio), stores the resulting compact `Arc<RenderImage>`s
//! in a bounded LRU cache with explicit texture retirement, and bounds
//! concurrent decodes so peak transient memory stays low.

use std::{
    collections::{HashMap, VecDeque},
    io::Cursor,
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{ImageFormat, RenderImage, Task};
use image::{DynamicImage, ImageDecoder as _, imageops::FilterType};

/// Maximum pixel extent on the longest side of a 64x64 user message thumbnail.
///
/// At 256 px max edge, a 16:9 4K photo downscales to 256x144 (~147 KiB BGRA,
/// >2x HiDPI coverage on a 64x64 `ObjectFit::Cover` tile) instead of 33.2 MiB.
pub(super) const USER_MESSAGE_THUMBNAIL_MAX_EDGE_PX: u32 = 256;

/// Maximum number of thumbnails decoded concurrently per cache to keep peak
/// transient decode memory and allocator arena growth bounded.
pub(super) const USER_MESSAGE_THUMBNAIL_MAX_IN_FLIGHT: usize = 2;

/// Safety cap for raw source file bytes read for thumbnail generation.
const MAX_THUMBNAIL_SOURCE_BYTES: u64 = 64 * 1024 * 1024;

/// Safety cap for decoded intermediate pixel buffers (matches GPUI's 512 MiB
/// static image decode ceiling).
const MAX_DECODED_IMAGE_BYTES: u64 = 512 * 1024 * 1024;

/// Cache key identifying one user message image attachment thumbnail.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) enum UserMessageThumbnailKey {
    /// A materialized or host-local image file on disk.
    Path(PathBuf),
    /// Cheap fingerprint (length + prefix + suffix) of an unmaterialized
    /// `data:image/...` URI fallback.
    DataUri(u64),
}

/// Owned input handed to a background worker on a one-time cache miss.
#[derive(Debug, Clone)]
pub(super) enum UserMessageThumbnailDecodeInput {
    Path(PathBuf),
    DataUri(String),
}

/// Lifecycle state of one thumbnail entry inside [`UserMessageThumbnailCache`].
#[derive(Clone)]
pub(super) enum UserMessageThumbnailState {
    Loading,
    Ready(Arc<RenderImage>),
    Failed,
}

struct UserMessageThumbnailEntry {
    state: UserMessageThumbnailState,
    last_used_stamp: u64,
    estimated_bytes: usize,
}

/// Queued thumbnail waiting for an in-flight decode slot.
pub(super) struct QueuedThumbnailDecode {
    pub(super) key: UserMessageThumbnailKey,
    pub(super) input: UserMessageThumbnailDecodeInput,
    pub(super) generation: u64,
}

/// Bounded LRU cache of compact user-message thumbnail `RenderImage`s.
///
/// Every eviction, replacement, or clear returns the retired `Arc<RenderImage>`s
/// so the workbench can pass them to `Window::drop_image` on the next frame and
/// free both CPU pixel buffers and GPU sprite-atlas tiles.
pub(super) struct UserMessageThumbnailCache {
    capacity: usize,
    next_stamp: u64,
    generation: u64,
    revision: u64,
    entries: HashMap<UserMessageThumbnailKey, UserMessageThumbnailEntry>,
    in_flight: HashMap<UserMessageThumbnailKey, Task<()>>,
    pending_queue: VecDeque<QueuedThumbnailDecode>,
}

impl UserMessageThumbnailCache {
    pub(super) fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            next_stamp: 0,
            generation: 0,
            revision: 0,
            entries: HashMap::new(),
            in_flight: HashMap::new(),
            pending_queue: VecDeque::new(),
        }
    }

    pub(super) fn revision(&self) -> u64 {
        self.revision
    }

    #[cfg(test)]
    pub(super) fn generation(&self) -> u64 {
        self.generation
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[cfg(test)]
    pub(super) fn in_flight_count(&self) -> usize {
        self.in_flight.len()
    }

    #[cfg(test)]
    pub(super) fn pending_queue_len(&self) -> usize {
        self.pending_queue.len()
    }

    pub(super) fn estimated_bytes(&self) -> usize {
        self.entries
            .values()
            .map(|entry| entry.estimated_bytes)
            .fold(0_usize, usize::saturating_add)
    }

    /// Look up `key`, refreshing its LRU recency when present.
    pub(super) fn get_and_touch(
        &mut self,
        key: &UserMessageThumbnailKey,
    ) -> Option<UserMessageThumbnailState> {
        let entry = self.entries.get_mut(key)?;
        self.next_stamp = self.next_stamp.wrapping_add(1);
        entry.last_used_stamp = self.next_stamp;
        Some(entry.state.clone())
    }

    /// Record `key` as loading and either admit it for immediate decode or
    /// enqueue it when the concurrency cap is full.
    ///
    /// Returns `(should_spawn_now, generation, retired_images)`.
    pub(super) fn enqueue_or_start(
        &mut self,
        key: UserMessageThumbnailKey,
        input: UserMessageThumbnailDecodeInput,
    ) -> (Option<QueuedThumbnailDecode>, Vec<Arc<RenderImage>>) {
        let retired = self.evict_for_insert(&key);
        self.next_stamp = self.next_stamp.wrapping_add(1);
        let stamp = self.next_stamp;
        self.entries.insert(
            key.clone(),
            UserMessageThumbnailEntry {
                state: UserMessageThumbnailState::Loading,
                last_used_stamp: stamp,
                estimated_bytes: 0,
            },
        );
        let request = QueuedThumbnailDecode {
            key,
            input,
            generation: self.generation,
        };
        if self.in_flight.len() < USER_MESSAGE_THUMBNAIL_MAX_IN_FLIGHT {
            (Some(request), retired)
        } else {
            self.pending_queue.push_back(request);
            (None, retired)
        }
    }

    /// Register the background decode task for an already-admitted `key`.
    pub(super) fn attach_task(&mut self, key: UserMessageThumbnailKey, task: Task<()>) {
        self.in_flight.insert(key, task);
    }

    /// Finish a background decode for `key` and pop the next queued request if
    /// capacity allows.
    ///
    /// Returns `(changed, next_queued, retired_images)`. If the cache was
    /// cleared or the key was evicted while decoding, any produced
    /// `RenderImage` is returned in `retired_images` instead of being cached.
    pub(super) fn complete(
        &mut self,
        key: &UserMessageThumbnailKey,
        generation: u64,
        image: Option<Arc<RenderImage>>,
    ) -> (bool, Option<QueuedThumbnailDecode>, Vec<Arc<RenderImage>>) {
        let mut retired = Vec::new();
        if generation != self.generation {
            if let Some(image) = image {
                retired.push(image);
            }
            return (false, None, retired);
        }
        self.in_flight.remove(key);
        let next = self.pop_next_queued();
        let Some(entry) = self.entries.get_mut(key) else {
            if let Some(image) = image {
                retired.push(image);
            }
            return (false, next, retired);
        };
        if let UserMessageThumbnailState::Ready(previous) = &entry.state {
            retired.push(previous.clone());
        }
        match image {
            Some(render_image) => {
                entry.estimated_bytes = render_image_estimated_bytes(&render_image);
                entry.state = UserMessageThumbnailState::Ready(render_image);
            }
            None => {
                entry.estimated_bytes = 0;
                entry.state = UserMessageThumbnailState::Failed;
            }
        }
        self.next_stamp = self.next_stamp.wrapping_add(1);
        entry.last_used_stamp = self.next_stamp;
        self.revision = self.revision.wrapping_add(1);
        (true, next, retired)
    }

    /// Insert a ready thumbnail directly (useful for tests or synchronous
    /// seeding), returning any LRU-evicted or replaced `RenderImage`s.
    #[cfg(test)]
    pub(super) fn insert_ready_for_test(
        &mut self,
        key: UserMessageThumbnailKey,
        image: Arc<RenderImage>,
    ) -> Vec<Arc<RenderImage>> {
        let mut retired = self.evict_for_insert(&key);
        if let Some(previous) = self.entries.remove(&key)
            && let UserMessageThumbnailState::Ready(prev_image) = previous.state
        {
            retired.push(prev_image);
        }
        self.in_flight.remove(&key);
        self.pending_queue.retain(|queued| queued.key != key);
        self.next_stamp = self.next_stamp.wrapping_add(1);
        let bytes = render_image_estimated_bytes(&image);
        self.entries.insert(
            key,
            UserMessageThumbnailEntry {
                state: UserMessageThumbnailState::Ready(image),
                last_used_stamp: self.next_stamp,
                estimated_bytes: bytes,
            },
        );
        self.revision = self.revision.wrapping_add(1);
        retired
    }

    /// Clear all cached thumbnails, cancel all in-flight and queued decodes,
    /// and return every `RenderImage` so the caller can drop its GPU texture.
    pub(super) fn clear(&mut self) -> Vec<Arc<RenderImage>> {
        let had_entries = !self.entries.is_empty()
            || !self.in_flight.is_empty()
            || !self.pending_queue.is_empty();
        self.generation = self.generation.wrapping_add(1);
        self.in_flight.clear();
        self.pending_queue.clear();
        let retired = self
            .entries
            .drain()
            .filter_map(|(_, entry)| match entry.state {
                UserMessageThumbnailState::Ready(image) => Some(image),
                UserMessageThumbnailState::Loading | UserMessageThumbnailState::Failed => None,
            })
            .collect();
        if had_entries {
            self.revision = self.revision.wrapping_add(1);
        }
        retired
    }

    fn pop_next_queued(&mut self) -> Option<QueuedThumbnailDecode> {
        while self.in_flight.len() < USER_MESSAGE_THUMBNAIL_MAX_IN_FLIGHT {
            let queued = self.pending_queue.pop_front()?;
            if queued.generation == self.generation && self.entries.contains_key(&queued.key) {
                return Some(queued);
            }
        }
        None
    }

    fn evict_for_insert(&mut self, incoming: &UserMessageThumbnailKey) -> Vec<Arc<RenderImage>> {
        let mut retired = Vec::new();
        if self.entries.contains_key(incoming) {
            return retired;
        }
        while self.entries.len() >= self.capacity {
            let Some(victim_key) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.last_used_stamp)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            self.in_flight.remove(&victim_key);
            self.pending_queue.retain(|queued| queued.key != victim_key);
            if let Some(evicted) = self.entries.remove(&victim_key)
                && let UserMessageThumbnailState::Ready(image) = evicted.state
            {
                retired.push(image);
            }
        }
        retired
    }
}

/// Compute aspect-ratio-preserving thumbnail pixel dimensions bounded by
/// `max_edge` on the longest side, without upscaling smaller images.
pub(super) fn thumbnail_target_dimensions(width: u32, height: u32, max_edge: u32) -> (u32, u32) {
    let width = width.max(1);
    let height = height.max(1);
    let max_edge = max_edge.max(1);
    let longest = width.max(height);
    if longest <= max_edge {
        return (width, height);
    }
    let scale = f64::from(max_edge) / f64::from(longest);
    let target_width = ((f64::from(width) * scale).round() as u32).clamp(1, max_edge);
    let target_height = ((f64::from(height) * scale).round() as u32).clamp(1, max_edge);
    (target_width, target_height)
}

/// Decode and downscale a thumbnail off the UI thread into a compact BGRA
/// [`RenderImage`].
pub(super) fn decode_user_message_thumbnail(
    input: &UserMessageThumbnailDecodeInput,
) -> Option<Arc<RenderImage>> {
    match input {
        UserMessageThumbnailDecodeInput::Path(path) => {
            decode_user_message_thumbnail_from_path(path, USER_MESSAGE_THUMBNAIL_MAX_EDGE_PX)
        }
        UserMessageThumbnailDecodeInput::DataUri(uri) => {
            let (format, bytes) = super::decode_data_image(uri)?;
            decode_user_message_thumbnail_from_bytes(
                &bytes,
                Some(format),
                USER_MESSAGE_THUMBNAIL_MAX_EDGE_PX,
            )
        }
    }
}

fn read_thumbnail_source_bytes(path: &Path, max_bytes: u64) -> Option<Vec<u8>> {
    use std::io::Read as _;

    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NONBLOCK);
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        // macOS `<sys/fcntl.h>`: `#define O_NONBLOCK 0x0004` (stable Darwin ABI).
        options.custom_flags(0x0004);
    }
    let file = options.open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > max_bytes {
        return None;
    }
    let initial_cap = meta.len().min(max_bytes).min(256 * 1024) as usize;
    let mut bytes = Vec::with_capacity(initial_cap);
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.is_empty() || bytes.len() as u64 > max_bytes {
        return None;
    }
    Some(bytes)
}

pub(super) fn decode_user_message_thumbnail_from_path(
    path: &Path,
    max_edge: u32,
) -> Option<Arc<RenderImage>> {
    let bytes = read_thumbnail_source_bytes(path, MAX_THUMBNAIL_SOURCE_BYTES)?;
    let format_hint = super::attachment_preview_image_format(path, None);
    decode_user_message_thumbnail_from_bytes(&bytes, format_hint, max_edge)
}

pub(super) fn decode_user_message_thumbnail_from_bytes(
    bytes: &[u8],
    format_hint: Option<ImageFormat>,
    max_edge: u32,
) -> Option<Arc<RenderImage>> {
    if bytes.is_empty() || bytes.len() as u64 > MAX_THUMBNAIL_SOURCE_BYTES {
        return None;
    }
    if format_hint == Some(ImageFormat::Svg) {
        return rasterize_svg_thumbnail(bytes, max_edge);
    }
    if let Some(render_image) = decode_raster_thumbnail(bytes, format_hint, max_edge) {
        return Some(render_image);
    }
    // Fallback for SVGs whose path or MIME did not explicitly declare SVG.
    rasterize_svg_thumbnail(bytes, max_edge)
}

fn decode_raster_thumbnail(
    bytes: &[u8],
    format_hint: Option<ImageFormat>,
    max_edge: u32,
) -> Option<Arc<RenderImage>> {
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    if reader.format().is_none()
        && let Some(format) = format_hint.and_then(gpui_format_to_image_format)
    {
        reader.set_format(format);
    }
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_DECODED_IMAGE_BYTES);
    reader.limits(limits);

    let mut decoder = reader.into_decoder().ok()?;
    let (width, height) = decoder.dimensions();
    if width == 0 || height == 0 {
        return None;
    }
    let required_bytes = decoder.total_bytes().max(
        u64::from(width)
            .saturating_mul(u64::from(height))
            .saturating_mul(4),
    );
    if required_bytes > MAX_DECODED_IMAGE_BYTES {
        return None;
    }
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut decoded = DynamicImage::from_decoder(decoder).ok()?;
    decoded.apply_orientation(orientation);

    let (target_width, target_height) =
        thumbnail_target_dimensions(decoded.width(), decoded.height(), max_edge);
    let resized = if (target_width, target_height) != (decoded.width(), decoded.height()) {
        decoded.resize_exact(target_width, target_height, FilterType::Triangle)
    } else {
        decoded
    };
    Some(rgba_image_into_bgra_render_image(resized.into_rgba8()))
}

fn rasterize_svg_thumbnail(bytes: &[u8], max_edge: u32) -> Option<Arc<RenderImage>> {
    let options = resvg::usvg::Options::default();
    let tree = resvg::usvg::Tree::from_data(bytes, &options).ok()?;
    let source_size = tree.size();
    let source_width = source_size.width();
    let source_height = source_size.height();
    if !source_width.is_finite()
        || !source_height.is_finite()
        || source_width <= 0.0
        || source_height <= 0.0
    {
        return None;
    }
    let (target_width, target_height) = thumbnail_target_dimensions(
        source_width.ceil().max(1.0) as u32,
        source_height.ceil().max(1.0) as u32,
        max_edge,
    );
    let scale_x = target_width as f32 / source_width;
    let scale_y = target_height as f32 / source_height;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(target_width, target_height)?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale_x, scale_y),
        &mut pixmap.as_mut(),
    );
    let mut pixels = pixmap.take();
    // Unpremultiply tiny-skia's RGBA pixels and convert to BGRA in one pass.
    for pixel in pixels.as_chunks_mut::<4>().0 {
        let alpha = u16::from(pixel[3]);
        if alpha > 0 && alpha < 255 {
            for channel in &mut pixel[..3] {
                if let Some(unpremultiplied) =
                    (u16::from(*channel) * 255 + alpha / 2).checked_div(alpha)
                {
                    *channel = unpremultiplied.min(255) as u8;
                }
            }
        }
        pixel.swap(0, 2);
    }
    let bgra = image::RgbaImage::from_raw(target_width, target_height, pixels)?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(bgra)])))
}

fn rgba_image_into_bgra_render_image(mut rgba: image::RgbaImage) -> Arc<RenderImage> {
    let pixels: &mut [u8] = rgba.as_mut();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Arc::new(RenderImage::new(vec![image::Frame::new(rgba)]))
}

fn gpui_format_to_image_format(format: ImageFormat) -> Option<image::ImageFormat> {
    match format {
        ImageFormat::Png => Some(image::ImageFormat::Png),
        ImageFormat::Jpeg => Some(image::ImageFormat::Jpeg),
        ImageFormat::Webp => Some(image::ImageFormat::WebP),
        ImageFormat::Gif => Some(image::ImageFormat::Gif),
        ImageFormat::Bmp => Some(image::ImageFormat::Bmp),
        ImageFormat::Tiff => Some(image::ImageFormat::Tiff),
        ImageFormat::Ico => Some(image::ImageFormat::Ico),
        ImageFormat::Pnm => Some(image::ImageFormat::Pnm),
        ImageFormat::Svg => None,
    }
}

fn render_image_estimated_bytes(image: &RenderImage) -> usize {
    (0..image.frame_count())
        .map(|frame| {
            let size = image.size(frame);
            (size.width.0.max(0) as usize)
                .saturating_mul(size.height.0.max(0) as usize)
                .saturating_mul(4)
        })
        .fold(0_usize, usize::saturating_add)
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;

    fn encode_solid_jpeg(width: u32, height: u32, rgb: [u8; 3]) -> Vec<u8> {
        let mut bytes = Vec::new();
        let img = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            width,
            height,
            image::Rgb(rgb),
        ));
        img.write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Jpeg)
            .expect("encode solid jpeg");
        bytes
    }

    fn encode_solid_png(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
        let mut bytes = Vec::new();
        let img = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            width,
            height,
            image::Rgba(rgba),
        ));
        img.write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
            .expect("encode solid png");
        bytes
    }

    fn dummy_render_image(width: u32, height: u32) -> Arc<RenderImage> {
        Arc::new(RenderImage::new(vec![image::Frame::new(
            image::RgbaImage::new(width, height),
        )]))
    }

    #[test]
    fn large_4k_jpeg_and_png_thumbnails_downscale_preserving_aspect_ratio_and_bgra_order() {
        let dir = tempfile::tempdir().expect("tempdir");

        // 3840x2160 4K JPEG (16:9) -> 256x144 (~147 KiB BGRA instead of ~33 MiB).
        let jpeg_bytes = encode_solid_jpeg(3840, 2160, [220, 40, 20]);
        let jpeg_path = dir.path().join("4k-shot.jpg");
        std::fs::write(&jpeg_path, &jpeg_bytes).expect("write 4k jpeg");
        let jpeg_thumb =
            decode_user_message_thumbnail_from_path(&jpeg_path, USER_MESSAGE_THUMBNAIL_MAX_EDGE_PX)
                .expect("4k jpeg thumbnail");
        assert_eq!(jpeg_thumb.size(0).width.0, 256);
        assert_eq!(jpeg_thumb.size(0).height.0, 144);
        assert_eq!(render_image_estimated_bytes(&jpeg_thumb), 256 * 144 * 4);

        // Same 4K JPEG via inline data: URI fallback also downscales cleanly.
        let data_uri = format!(
            "data:image/jpeg;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(&jpeg_bytes)
        );
        let data_thumb =
            decode_user_message_thumbnail(&UserMessageThumbnailDecodeInput::DataUri(data_uri))
                .expect("data uri 4k jpeg thumbnail");
        assert_eq!(data_thumb.size(0).width.0, 256);
        assert_eq!(data_thumb.size(0).height.0, 144);

        // 2048x1024 PNG (2:1) -> 256x128 with exact RGBA->BGRA channel swap.
        let png_bytes = encode_solid_png(2048, 1024, [240, 100, 15, 255]);
        let png_thumb = decode_user_message_thumbnail_from_bytes(
            &png_bytes,
            Some(ImageFormat::Png),
            USER_MESSAGE_THUMBNAIL_MAX_EDGE_PX,
        )
        .expect("2k png thumbnail");
        assert_eq!(png_thumb.size(0).width.0, 256);
        assert_eq!(png_thumb.size(0).height.0, 128);
        let first_pixel = &png_thumb.as_bytes(0).expect("bgra bytes")[..4];
        assert_eq!(
            first_pixel,
            &[15, 100, 240, 255],
            "RenderImage pixels must be in BGRA order"
        );

        // Small image is never upscaled.
        let small_png = encode_solid_png(64, 48, [10, 20, 30, 255]);
        let small_thumb = decode_user_message_thumbnail_from_bytes(
            &small_png,
            Some(ImageFormat::Png),
            USER_MESSAGE_THUMBNAIL_MAX_EDGE_PX,
        )
        .expect("small png thumbnail");
        assert_eq!(small_thumb.size(0).width.0, 64);
        assert_eq!(small_thumb.size(0).height.0, 48);

        // SVG thumbnail rasterizes into bounded dimensions.
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="800" height="400"><rect width="800" height="400" fill="#ff0000"/></svg>"##;
        let svg_thumb = decode_user_message_thumbnail_from_bytes(
            svg,
            Some(ImageFormat::Svg),
            USER_MESSAGE_THUMBNAIL_MAX_EDGE_PX,
        )
        .expect("svg thumbnail");
        assert_eq!(svg_thumb.size(0).width.0, 256);
        assert_eq!(svg_thumb.size(0).height.0, 128);
    }

    #[test]
    fn thumbnail_lru_cache_evicts_least_recently_used_and_returns_retired_render_images() {
        let mut cache = UserMessageThumbnailCache::new(2);
        let key_a = UserMessageThumbnailKey::DataUri(1);
        let key_b = UserMessageThumbnailKey::DataUri(2);
        let key_c = UserMessageThumbnailKey::DataUri(3);

        let img_a = dummy_render_image(64, 64);
        let img_b = dummy_render_image(64, 64);
        let img_c = dummy_render_image(64, 64);

        assert!(
            cache
                .insert_ready_for_test(key_a.clone(), img_a.clone())
                .is_empty()
        );
        assert!(
            cache
                .insert_ready_for_test(key_b.clone(), img_b.clone())
                .is_empty()
        );
        assert_eq!(cache.len(), 2);

        // Touch A so B becomes least recently used.
        assert!(matches!(
            cache.get_and_touch(&key_a),
            Some(UserMessageThumbnailState::Ready(_))
        ));

        // Inserting C must evict B and return B's RenderImage for Window::drop_image.
        let retired = cache.insert_ready_for_test(key_c.clone(), img_c.clone());
        assert_eq!(retired.len(), 1);
        assert_eq!(retired[0].id, img_b.id);
        assert!(cache.get_and_touch(&key_b).is_none());
        assert!(cache.get_and_touch(&key_a).is_some());
        assert!(cache.get_and_touch(&key_c).is_some());

        // Clearing returns all remaining RenderImages and invalidates stale completions.
        let old_generation = cache.generation();
        let cleared = cache.clear();
        assert_eq!(cleared.len(), 2);
        assert!(cache.is_empty());
        assert_eq!(cache.estimated_bytes(), 0);
        assert_ne!(cache.generation(), old_generation);

        let late_img = dummy_render_image(32, 32);
        let (changed, next, late_retired) =
            cache.complete(&key_a, old_generation, Some(late_img.clone()));
        assert!(!changed);
        assert!(next.is_none());
        assert_eq!(late_retired.len(), 1);
        assert_eq!(late_retired[0].id, late_img.id);
        assert!(cache.is_empty());
    }

    #[gpui::test]
    fn thumbnail_cache_bounds_in_flight_concurrency_and_drains_fifo_queue(
        cx: &mut gpui::TestAppContext,
    ) {
        let mut cache = UserMessageThumbnailCache::new(8);
        let mut admitted = Vec::new();
        for idx in 0..5_u64 {
            let key = UserMessageThumbnailKey::DataUri(idx);
            let input = UserMessageThumbnailDecodeInput::DataUri(String::new());
            let (req, retired) = cache.enqueue_or_start(key.clone(), input);
            assert!(retired.is_empty());
            if let Some(req) = req {
                let task = cx.background_executor.spawn(async {});
                cache.attach_task(key, task);
                admitted.push(req);
            }
        }
        assert_eq!(admitted.len(), USER_MESSAGE_THUMBNAIL_MAX_IN_FLIGHT);
        assert_eq!(
            cache.in_flight_count(),
            USER_MESSAGE_THUMBNAIL_MAX_IN_FLIGHT
        );
        assert_eq!(
            cache.pending_queue_len(),
            5 - USER_MESSAGE_THUMBNAIL_MAX_IN_FLIGHT
        );

        let first = &admitted[0];
        let (changed, next, retired) = cache.complete(
            &first.key,
            first.generation,
            Some(dummy_render_image(16, 16)),
        );
        assert!(changed);
        assert!(retired.is_empty());
        let next = next.expect("completing one decode should pop the next queued request");
        assert_eq!(next.key, UserMessageThumbnailKey::DataUri(2));
        assert_eq!(cache.pending_queue_len(), 2);
    }

    #[test]
    fn thumbnail_path_reader_bounds_single_open_allows_symlinks_and_rejects_non_files() {
        let dir = tempfile::tempdir().expect("tempdir");

        let png_bytes = encode_solid_png(128, 64, [20, 120, 220, 255]);
        let png_path = dir.path().join("sample.png");
        std::fs::write(&png_path, &png_bytes).expect("write png");

        // Exact cap passes and cap - 1 rejects.
        assert_eq!(
            read_thumbnail_source_bytes(&png_path, png_bytes.len() as u64).as_deref(),
            Some(png_bytes.as_slice())
        );
        assert!(read_thumbnail_source_bytes(&png_path, (png_bytes.len() - 1) as u64).is_none());

        // Empty file returns None.
        let empty_path = dir.path().join("empty.png");
        std::fs::write(&empty_path, b"").expect("write empty");
        assert!(
            decode_user_message_thumbnail_from_path(
                &empty_path,
                USER_MESSAGE_THUMBNAIL_MAX_EDGE_PX
            )
            .is_none()
        );

        // Directory returns None.
        let subdir = dir.path().join("subdir");
        std::fs::create_dir(&subdir).expect("create subdir");
        assert!(
            decode_user_message_thumbnail_from_path(&subdir, USER_MESSAGE_THUMBNAIL_MAX_EDGE_PX)
                .is_none()
        );

        // Oversized file (> MAX_THUMBNAIL_SOURCE_BYTES) returns None without reading unbounded bytes.
        let oversized = dir.path().join("oversized.png");
        let oversized_file = std::fs::File::create(&oversized).expect("create oversized");
        oversized_file
            .set_len(MAX_THUMBNAIL_SOURCE_BYTES + 1)
            .expect("extend oversized");
        drop(oversized_file);
        assert!(
            decode_user_message_thumbnail_from_path(&oversized, USER_MESSAGE_THUMBNAIL_MAX_EDGE_PX)
                .is_none()
        );

        // Valid symlink to a regular image file is allowed for user attachments.
        #[cfg(unix)]
        {
            let link_path = dir.path().join("linked.png");
            std::os::unix::fs::symlink(&png_path, &link_path).expect("create symlink");
            let linked_thumb = decode_user_message_thumbnail_from_path(
                &link_path,
                USER_MESSAGE_THUMBNAIL_MAX_EDGE_PX,
            )
            .expect("valid symlinked attachment should decode");
            assert_eq!(linked_thumb.size(0).width.0, 128);
            assert_eq!(linked_thumb.size(0).height.0, 64);
        }

        // Non-regular FIFO never blocks and returns None immediately.
        #[cfg(target_os = "linux")]
        {
            use std::ffi::CString;
            use std::os::unix::ffi::OsStrExt as _;
            let fifo_path = dir.path().join("attachment.fifo");
            let c_path = CString::new(fifo_path.as_os_str().as_bytes()).expect("cstr fifo");
            let rc = unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) };
            assert_eq!(rc, 0, "mkfifo should succeed");
            assert!(
                decode_user_message_thumbnail_from_path(
                    &fifo_path,
                    USER_MESSAGE_THUMBNAIL_MAX_EDGE_PX
                )
                .is_none(),
                "FIFO must return None without blocking"
            );
        }
    }
}
