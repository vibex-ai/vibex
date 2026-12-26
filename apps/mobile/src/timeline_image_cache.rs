//! Bounded off-UI-thread image materialization, thumbnail downscaling, and LRU
//! cache for mobile timeline previews (viewed-image tool calls and hydrated
//! user message attachments).
//!
//! Why this exists (preventing #139-style memory & UI-thread regressions):
//! - Passing multi-MB `data:image/...;base64,...` strings into reactive UI
//!   state (`ActivityView`, `AttachmentItem`, `Signal`s) clones megabytes on
//!   every `publish()` and forces `nsh_core::ImageSource::inline` to decode
//!   base64 + hash SHA-256 synchronously on the UI thread.
//! - Passing a 4K/12MP image directly into a scrolling timeline card forces
//!   full-resolution decoding (~33–48 MiB RGBA) for a compact preview box.
//!
//! Instead, every hydrated image payload is decoded and materialized off the UI
//! thread behind a strict decode concurrency cap into two content-addressed
//! files inside a bounded LRU cache directory:
//! - A downscaled thumbnail file (`<= 512px` max edge for timeline cards,
//!   `<= 256px` for 68px user tiles, aspect-ratio preserved, never upscaled,
//!   EXIF orientation applied) handed to `nsh`'s native image loader via a tiny
//!   `file://` URI so scrolling stays fast and memory stays tiny.
//! - The full-resolution file kept on disk for on-demand tap-to-open
//!   full-screen preview in `attachment_preview_sheet`, never decoded while
//!   scrolling.
//!
//! Eviction, session switch, and drop release both in-memory metadata and
//! unreferenced disk files deterministically.

use std::{
    collections::{BTreeSet, HashMap},
    io::Cursor,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use base64::Engine as _;
use image::{DynamicImage, ImageDecoder as _, imageops::FilterType, metadata::Orientation};
use sha2::{Digest as _, Sha256};
use tokio::sync::Semaphore;
use vibex_core::TimelinePayload;

/// Maximum pixel extent on the longest side of a mobile timeline viewed-image
/// preview thumbnail (preserves aspect ratio, never upscales).
pub(crate) const MOBILE_TIMELINE_THUMBNAIL_MAX_EDGE_PX: u32 = 512;

/// Maximum pixel extent on the longest side of a mobile 68pt user-message
/// attachment thumbnail tile (>3x HiDPI sharp, tiny bitmap footprint).
pub(crate) const MOBILE_USER_THUMBNAIL_MAX_EDGE_PX: u32 = 256;

/// Maximum concurrent off-thread decode/downscale workers so transient memory
/// stays strictly bounded on mobile devices.
pub(crate) const MAX_CONCURRENT_IMAGE_DECODES: usize = 2;

/// Maximum logical cache entries retained in the LRU cache.
pub(crate) const MOBILE_IMAGE_CACHE_MAX_ENTRIES: usize = 32;

/// Maximum total tracked disk bytes across cached full-res + thumbnail files.
pub(crate) const MOBILE_IMAGE_CACHE_MAX_DISK_BYTES: u64 = 48 * 1024 * 1024;

/// Maximum raw image bytes accepted for off-thread materialization.
const MAX_MOBILE_IMAGE_SOURCE_BYTES: usize = 12 * 1024 * 1024;

/// Maximum decoded intermediate RGBA pixel buffer bytes allowed during
/// thumbnail downscaling (blocks decompression bombs).
const MAX_MOBILE_DECODED_IMAGE_BYTES: u64 = 256 * 1024 * 1024;

/// Maximum image blocks materialized for a single activity row.
const MAX_IMAGES_PER_ACTIVITY: usize = 8;

/// Threshold below which an already-bounded upright raster file can be reused
/// directly as its own thumbnail without re-encoding.
const REUSE_ORIGINAL_AS_THUMBNAIL_MAX_BYTES: usize = 256 * 1024;

static TEMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Raw inline image source extracted from a hydrated `ToolCall` /
/// `FileOperation` content block or `UserMessage` attachment, ready to hand to
/// a background blocking worker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RawInlineImageSource {
    pub(crate) label: String,
    pub(crate) mime_type: Option<String>,
    /// Either a `data:image/...` URI or a raw base64 payload string.
    pub(crate) payload: String,
}

/// Compact materialized image handle stored in the mobile LRU cache and
/// projected into reactive UI state. Holds only short `file://` URIs and
/// intrinsic dimensions — never multi-MB base64 strings or RGBA pixel buffers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MaterializedImage {
    pub(crate) label: String,
    pub(crate) mime_type: String,
    pub(crate) digest: String,
    pub(crate) thumbnail_uri: String,
    pub(crate) full_uri: String,
    pub(crate) thumbnail_path: PathBuf,
    pub(crate) full_path: PathBuf,
    /// Upright intrinsic width in pixels (0 if unknown).
    pub(crate) width: u32,
    /// Upright intrinsic height in pixels (0 if unknown).
    pub(crate) height: u32,
    /// Thumbnail width in pixels (0 if vector/unresized unknown).
    pub(crate) thumbnail_width: u32,
    /// Thumbnail height in pixels (0 if vector/unresized unknown).
    pub(crate) thumbnail_height: u32,
    pub(crate) full_bytes: u64,
    pub(crate) thumbnail_bytes: u64,
}

impl MaterializedImage {
    /// Distinct tracked disk files and their byte sizes belonging to this
    /// materialized image.
    fn disk_files(&self) -> Vec<(PathBuf, u64)> {
        if self.thumbnail_path == self.full_path {
            vec![(self.full_path.clone(), self.full_bytes)]
        } else {
            vec![
                (self.full_path.clone(), self.full_bytes),
                (self.thumbnail_path.clone(), self.thumbnail_bytes),
            ]
        }
    }
}

/// Logical key identifying a cached set of materialized images.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum MobileImageCacheKey {
    ActivityRow {
        session_id: String,
        row_id: String,
        sequence: i64,
    },
    UserMessage {
        session_id: String,
        sequence: i64,
    },
}

struct CachedImageEntry {
    session_id: String,
    images: Vec<MaterializedImage>,
    last_used_stamp: u64,
}

#[derive(Clone, Copy, Debug)]
struct TrackedDiskFile {
    refcount: usize,
    bytes: u64,
}

/// Bounded LRU cache of materialized mobile timeline images with refcounted
/// disk eviction, session-switch cleanup, and a bounded decode concurrency
/// semaphore.
pub(crate) struct MobileImageCache {
    cache_dir: PathBuf,
    max_entries: usize,
    max_disk_bytes: u64,
    next_stamp: u64,
    generation: u64,
    entries: HashMap<MobileImageCacheKey, CachedImageEntry>,
    disk_files: HashMap<PathBuf, TrackedDiskFile>,
    total_disk_bytes: u64,
    decode_semaphore: Arc<Semaphore>,
}

impl MobileImageCache {
    /// Creates a cache rooted under `nsh_core::data_dir()` (or the user-private
    /// fallback mobile data dir when running headlessly).
    pub(crate) fn new_default() -> Self {
        let base = nsh_core::data_dir().unwrap_or_else(crate::fallback_mobile_data_dir);
        let dir = base.join("timeline-image-cache");
        // Best-effort sweep of orphaned files left behind by a prior crash so
        // disk usage cannot grow unbounded across app restarts.
        prune_stale_cache_dir(&dir);
        Self::with_limits(
            dir,
            MOBILE_IMAGE_CACHE_MAX_ENTRIES,
            MOBILE_IMAGE_CACHE_MAX_DISK_BYTES,
        )
    }

    pub(crate) fn with_limits(cache_dir: PathBuf, max_entries: usize, max_disk_bytes: u64) -> Self {
        let cache_dir = if cache_dir.is_absolute() {
            cache_dir
        } else {
            std::env::current_dir()
                .map(|cwd| cwd.join(&cache_dir))
                .unwrap_or(cache_dir)
        };
        Self {
            cache_dir,
            max_entries: max_entries.max(1),
            max_disk_bytes: max_disk_bytes.max(1),
            next_stamp: 0,
            generation: 0,
            entries: HashMap::new(),
            disk_files: HashMap::new(),
            total_disk_bytes: 0,
            decode_semaphore: Arc::new(Semaphore::new(MAX_CONCURRENT_IMAGE_DECODES)),
        }
    }

    pub(crate) fn cache_dir(&self) -> PathBuf {
        self.cache_dir.clone()
    }

    pub(crate) fn decode_semaphore(&self) -> Arc<Semaphore> {
        Arc::clone(&self.decode_semaphore)
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    pub(crate) fn total_disk_bytes(&self) -> u64 {
        self.total_disk_bytes
    }

    /// Look up `key`, refreshing its LRU recency when present.
    pub(crate) fn get_and_touch(
        &mut self,
        key: &MobileImageCacheKey,
    ) -> Option<Vec<MaterializedImage>> {
        let entry = self.entries.get_mut(key)?;
        self.next_stamp = self.next_stamp.wrapping_add(1);
        entry.last_used_stamp = self.next_stamp;
        Some(entry.images.clone())
    }

    /// Non-mutating lookup used during `publish()` where only a shared borrow
    /// is needed.
    pub(crate) fn get(&self, key: &MobileImageCacheKey) -> Option<&[MaterializedImage]> {
        self.entries.get(key).map(|entry| entry.images.as_slice())
    }

    /// Inserts materialized images under `key`, evicting least-recently-used
    /// entries until both entry count and disk byte caps are satisfied.
    /// Returns the disk paths unlinked during eviction.
    pub(crate) fn insert(
        &mut self,
        key: MobileImageCacheKey,
        session_id: String,
        images: Vec<MaterializedImage>,
    ) -> Vec<PathBuf> {
        let mut removed_paths = Vec::new();
        if let Some(previous) = self.entries.remove(&key) {
            self.release_entry_files(&previous.images, &mut removed_paths);
        }
        self.retain_entry_files(&images);
        self.next_stamp = self.next_stamp.wrapping_add(1);
        self.entries.insert(
            key.clone(),
            CachedImageEntry {
                session_id,
                images,
                last_used_stamp: self.next_stamp,
            },
        );
        self.evict_over_budget(&key, &mut removed_paths);
        removed_paths
    }

    /// Removes every entry not belonging to `active_session_id`, freeing both
    /// memory metadata and unreferenced disk files immediately on session switch.
    pub(crate) fn retain_only_session(&mut self, active_session_id: Option<&str>) -> Vec<PathBuf> {
        let victims: Vec<MobileImageCacheKey> = self
            .entries
            .iter()
            .filter(|(_, entry)| active_session_id != Some(entry.session_id.as_str()))
            .map(|(key, _)| key.clone())
            .collect();
        let had_victims = !victims.is_empty();
        let mut removed_paths = Vec::new();
        for key in victims {
            if let Some(entry) = self.entries.remove(&key) {
                self.release_entry_files(&entry.images, &mut removed_paths);
            }
        }
        if had_victims || active_session_id.is_none() {
            self.generation = self.generation.wrapping_add(1);
        }
        removed_paths
    }

    /// Drops all cached entries, advances `generation` so in-flight background
    /// results are discarded, and deletes every tracked disk file.
    pub(crate) fn clear_all(&mut self) -> Vec<PathBuf> {
        self.generation = self.generation.wrapping_add(1);
        let mut removed_paths = Vec::new();
        let drained: Vec<CachedImageEntry> = self.entries.drain().map(|(_, entry)| entry).collect();
        for entry in drained {
            self.release_entry_files(&entry.images, &mut removed_paths);
        }
        self.disk_files.clear();
        self.total_disk_bytes = 0;
        removed_paths
    }

    /// Cleans up disk files produced by a background task whose result arrived
    /// after a session switch or generation invalidation, without touching any
    /// file currently referenced by a live cache entry.
    pub(crate) fn discard_unreferenced(&self, images: &[MaterializedImage]) {
        for image in images {
            for (path, _) in image.disk_files() {
                if !self.disk_files.contains_key(&path) {
                    remove_regular_cache_file(&path);
                }
            }
        }
    }

    fn retain_entry_files(&mut self, images: &[MaterializedImage]) {
        for image in images {
            for (path, bytes) in image.disk_files() {
                match self.disk_files.get_mut(&path) {
                    Some(tracked) => {
                        tracked.refcount = tracked.refcount.saturating_add(1);
                    }
                    None => {
                        self.disk_files
                            .insert(path, TrackedDiskFile { refcount: 1, bytes });
                        self.total_disk_bytes = self.total_disk_bytes.saturating_add(bytes);
                    }
                }
            }
        }
    }

    fn release_entry_files(
        &mut self,
        images: &[MaterializedImage],
        removed_paths: &mut Vec<PathBuf>,
    ) {
        for image in images {
            for (path, _) in image.disk_files() {
                let should_remove = if let Some(tracked) = self.disk_files.get_mut(&path) {
                    tracked.refcount = tracked.refcount.saturating_sub(1);
                    tracked.refcount == 0
                } else {
                    false
                };
                if should_remove && let Some(tracked) = self.disk_files.remove(&path) {
                    self.total_disk_bytes = self.total_disk_bytes.saturating_sub(tracked.bytes);
                    remove_regular_cache_file(&path);
                    removed_paths.push(path);
                }
            }
        }
    }

    fn evict_over_budget(
        &mut self,
        protected_key: &MobileImageCacheKey,
        removed_paths: &mut Vec<PathBuf>,
    ) {
        loop {
            let over_count = self.entries.len() > self.max_entries;
            let over_bytes = self.total_disk_bytes > self.max_disk_bytes;
            if !over_count && !over_bytes {
                break;
            }
            let Some(victim_key) = self
                .entries
                .iter()
                .filter(|(key, _)| *key != protected_key)
                .min_by_key(|(_, entry)| entry.last_used_stamp)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            if let Some(evicted) = self.entries.remove(&victim_key) {
                self.release_entry_files(&evicted.images, removed_paths);
            }
        }
    }
}

impl Drop for MobileImageCache {
    fn drop(&mut self) {
        let _ = self.clear_all();
    }
}

/// Extracts renderable inline image sources from a hydrated `ToolCall` or
/// `FileOperation` payload's `raw_extension.content_blocks` (supporting both
/// raw base64 + `mime_type` and `data:image/...` URIs).
pub(crate) fn extract_tool_call_image_sources(
    payload: &TimelinePayload,
    fallback_label: Option<&str>,
) -> Vec<RawInlineImageSource> {
    let Some(extension) = payload.raw_extension() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for block in &extension.content_blocks {
        if out.len() >= MAX_IMAGES_PER_ACTIVITY {
            break;
        }
        if !block.has_inline_image_payload() {
            continue;
        }
        let payload_str = block
            .data
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .or_else(|| {
                block
                    .uri
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| vibex_core::is_data_image_uri(value))
            });
        let Some(payload_str) = payload_str else {
            continue;
        };
        let summary = block.summary.trim();
        let label = if !summary.is_empty()
            && !summary.eq_ignore_ascii_case("image")
            && !summary.starts_with("image/")
        {
            summary.to_owned()
        } else if let Some(fallback) = fallback_label.map(str::trim).filter(|s| !s.is_empty()) {
            fallback.to_owned()
        } else {
            "Image".to_owned()
        };
        out.push(RawInlineImageSource {
            label,
            mime_type: block.mime_type.clone(),
            payload: payload_str.to_owned(),
        });
    }
    out
}

/// Runs off-thread base64 decoding, full-res materialization, and bounded
/// thumbnail downscaling behind `decode_semaphore`.
pub(crate) async fn materialize_inline_images_off_thread(
    cache_dir: PathBuf,
    decode_semaphore: Arc<Semaphore>,
    sources: Vec<RawInlineImageSource>,
    max_edge_px: u32,
) -> Vec<MaterializedImage> {
    if sources.is_empty() {
        return Vec::new();
    }
    let Ok(_permit) = decode_semaphore.acquire_owned().await else {
        return Vec::new();
    };
    tokio::task::spawn_blocking(move || {
        let mut materialized = Vec::with_capacity(sources.len());
        for source in sources {
            if let Some(entry) =
                materialize_single_source_blocking(&cache_dir, &source, max_edge_px)
            {
                materialized.push(entry);
            }
        }
        materialized
    })
    .await
    .unwrap_or_default()
}

/// Computes aspect-ratio-preserving thumbnail dimensions bounded by `max_edge`
/// on the longest side, without upscaling smaller images.
pub(crate) fn thumbnail_target_dimensions(width: u32, height: u32, max_edge: u32) -> (u32, u32) {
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

/// Decodes one raw inline image source (`data:` URI or raw base64 + mime),
/// materializes the full-res file + bounded downscaled thumbnail on disk, and
/// returns compact `file://` handles + upright intrinsic dimensions.
pub(crate) fn materialize_single_source_blocking(
    cache_dir: &Path,
    source: &RawInlineImageSource,
    max_edge_px: u32,
) -> Option<MaterializedImage> {
    let (decoded_mime, raw_bytes) =
        decode_inline_image_payload(&source.payload, source.mime_type.as_deref())?;
    if raw_bytes.is_empty() || raw_bytes.len() > MAX_MOBILE_IMAGE_SOURCE_BYTES {
        return None;
    }
    materialize_raw_bytes_blocking(
        cache_dir,
        &source.label,
        &decoded_mime,
        &raw_bytes,
        max_edge_px,
    )
}

pub(crate) fn materialize_raw_bytes_blocking(
    cache_dir: &Path,
    label: &str,
    mime_hint: &str,
    raw_bytes: &[u8],
    max_edge_px: u32,
) -> Option<MaterializedImage> {
    if raw_bytes.is_empty() || raw_bytes.len() > MAX_MOBILE_IMAGE_SOURCE_BYTES {
        return None;
    }
    ensure_private_dir(cache_dir).ok()?;

    let digest = content_digest_hex(raw_bytes);
    let is_svg = mime_hint.eq_ignore_ascii_case("image/svg+xml") || nsh_core::svg::sniff(raw_bytes);
    let normalized_mime = normalize_mime_type(mime_hint, raw_bytes, is_svg);
    let full_ext = mime_extension(&normalized_mime);
    let full_path = cache_dir.join(format!("full-{digest}.{full_ext}"));
    write_content_addressed_file(&full_path, raw_bytes).ok()?;
    let full_uri = path_to_file_uri(&full_path)?;
    let full_bytes = raw_bytes.len() as u64;

    if is_svg {
        let (width, height) = match nsh_core::image::Natural::of(raw_bytes) {
            Some(nsh_core::image::Natural::Vector(size)) => (
                size.width.0.ceil().max(0.0) as u32,
                size.height.0.ceil().max(0.0) as u32,
            ),
            Some(nsh_core::image::Natural::Pixels(w, h)) => (w, h),
            None => (0, 0),
        };
        return Some(MaterializedImage {
            label: label.to_owned(),
            mime_type: normalized_mime,
            digest,
            thumbnail_uri: full_uri.clone(),
            full_uri,
            thumbnail_path: full_path.clone(),
            full_path,
            width,
            height,
            thumbnail_width: width,
            thumbnail_height: height,
            full_bytes,
            thumbnail_bytes: full_bytes,
        });
    }

    // Decode raster image off-thread to measure upright intrinsic dimensions and
    // generate a compact downscaled thumbnail file so the scrolling timeline
    // never decodes 4K/12MP bitmaps.
    if let Some(raster) = build_raster_thumbnail(
        cache_dir,
        &digest,
        raw_bytes,
        &normalized_mime,
        max_edge_px,
        &full_path,
    ) {
        let thumbnail_uri = path_to_file_uri(&raster.thumbnail_path)?;
        return Some(MaterializedImage {
            label: label.to_owned(),
            mime_type: normalized_mime,
            digest,
            thumbnail_uri,
            full_uri,
            thumbnail_path: raster.thumbnail_path,
            full_path,
            width: raster.intrinsic_width,
            height: raster.intrinsic_height,
            thumbnail_width: raster.thumb_width,
            thumbnail_height: raster.thumb_height,
            full_bytes,
            thumbnail_bytes: raster.thumb_bytes,
        });
    }

    // Fallback for uncommon formats (e.g. HEIC/AVIF) that the OS native image
    // pipeline can still render from disk even if the Rust raster decoder does
    // not support them.
    let (width, height) = match nsh_core::image::Natural::of(raw_bytes) {
        Some(nsh_core::image::Natural::Pixels(w, h)) => (w, h),
        _ => (0, 0),
    };
    Some(MaterializedImage {
        label: label.to_owned(),
        mime_type: normalized_mime,
        digest,
        thumbnail_uri: full_uri.clone(),
        full_uri,
        thumbnail_path: full_path.clone(),
        full_path,
        width,
        height,
        thumbnail_width: width,
        thumbnail_height: height,
        full_bytes,
        thumbnail_bytes: full_bytes,
    })
}

struct BuiltRasterThumbnail {
    thumbnail_path: PathBuf,
    intrinsic_width: u32,
    intrinsic_height: u32,
    thumb_width: u32,
    thumb_height: u32,
    thumb_bytes: u64,
}

fn build_raster_thumbnail(
    cache_dir: &Path,
    digest: &str,
    raw_bytes: &[u8],
    mime: &str,
    max_edge_px: u32,
    full_path: &Path,
) -> Option<BuiltRasterThumbnail> {
    let mut reader = image::ImageReader::new(Cursor::new(raw_bytes))
        .with_guessed_format()
        .ok()?;
    if reader.format().is_none()
        && let Some(format) = image_format_from_mime(mime)
    {
        reader.set_format(format);
    }
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_MOBILE_DECODED_IMAGE_BYTES);
    reader.limits(limits);

    let mut decoder = reader.into_decoder().ok()?;
    let (raw_w, raw_h) = decoder.dimensions();
    if raw_w == 0 || raw_h == 0 {
        return None;
    }
    let required_bytes = decoder.total_bytes().max(
        u64::from(raw_w)
            .saturating_mul(u64::from(raw_h))
            .saturating_mul(4),
    );
    if required_bytes > MAX_MOBILE_DECODED_IMAGE_BYTES {
        return None;
    }
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut decoded = DynamicImage::from_decoder(decoder).ok()?;
    decoded.apply_orientation(orientation);

    let intrinsic_width = decoded.width();
    let intrinsic_height = decoded.height();
    let (thumb_width, thumb_height) =
        thumbnail_target_dimensions(intrinsic_width, intrinsic_height, max_edge_px);

    // If the original file is already small, upright, and within the thumbnail
    // dimensions, reuse it directly instead of re-encoding a duplicate file.
    if (thumb_width, thumb_height) == (intrinsic_width, intrinsic_height)
        && orientation == Orientation::NoTransforms
        && raw_bytes.len() <= REUSE_ORIGINAL_AS_THUMBNAIL_MAX_BYTES
        && matches!(
            mime,
            "image/png" | "image/jpeg" | "image/webp" | "image/gif" | "image/bmp"
        )
    {
        return Some(BuiltRasterThumbnail {
            thumbnail_path: full_path.to_path_buf(),
            intrinsic_width,
            intrinsic_height,
            thumb_width,
            thumb_height,
            thumb_bytes: raw_bytes.len() as u64,
        });
    }

    let resized = if (thumb_width, thumb_height) != (intrinsic_width, intrinsic_height) {
        decoded.resize_exact(thumb_width, thumb_height, FilterType::Triangle)
    } else {
        decoded
    };

    let has_alpha = resized.color().has_alpha();
    let (thumb_ext, encoded_thumb) = if has_alpha {
        let mut buf = Vec::new();
        resized
            .write_to(&mut Cursor::new(&mut buf), image::ImageFormat::Png)
            .ok()?;
        ("png", buf)
    } else {
        let mut buf = Vec::new();
        let rgb = resized.into_rgb8();
        let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, 85);
        encoder.encode_image(&rgb).ok()?;
        ("jpg", buf)
    };

    let thumb_path = cache_dir.join(format!("thumb-{max_edge_px}-{digest}.{thumb_ext}"));
    write_content_addressed_file(&thumb_path, &encoded_thumb).ok()?;
    Some(BuiltRasterThumbnail {
        thumbnail_path: thumb_path,
        intrinsic_width,
        intrinsic_height,
        thumb_width,
        thumb_height,
        thumb_bytes: encoded_thumb.len() as u64,
    })
}

fn decode_inline_image_payload(
    payload: &str,
    mime_hint: Option<&str>,
) -> Option<(String, Vec<u8>)> {
    let trimmed = payload.trim();
    if trimmed.is_empty() {
        return None;
    }
    if vibex_core::is_data_uri(trimmed) {
        // Check approximate decoded size before allocating.
        let (_, body) = trimmed.split_once(',')?;
        let approx_bytes = (body.len() * 3) / 4;
        if approx_bytes > MAX_MOBILE_IMAGE_SOURCE_BYTES.saturating_add(1024) {
            return None;
        }
        // Normalize lowercase "data:" prefix for `nsh_core::image::decode_data_uri`.
        let normalized_uri = if trimmed.starts_with("data:") {
            std::borrow::Cow::Borrowed(trimmed)
        } else {
            let rest = &trimmed[5..];
            std::borrow::Cow::Owned(format!("data:{rest}"))
        };
        let (mime, bytes) = nsh_core::image::decode_data_uri(&normalized_uri).ok()?;
        if bytes.is_empty() || bytes.len() > MAX_MOBILE_IMAGE_SOURCE_BYTES {
            return None;
        }
        let mime = mime.split(';').next().unwrap_or_default().trim();
        let resolved_mime = if !mime.is_empty() {
            mime.to_ascii_lowercase()
        } else {
            mime_hint
                .map(str::trim)
                .filter(|m| !m.is_empty())
                .unwrap_or("image/png")
                .to_ascii_lowercase()
        };
        return Some((resolved_mime, bytes));
    }

    // Raw base64 payload.
    let approx_bytes = (trimmed.len() * 3) / 4;
    if approx_bytes > MAX_MOBILE_IMAGE_SOURCE_BYTES.saturating_add(1024) {
        return None;
    }
    let bytes = decode_base64_flexible(trimmed)?;
    if bytes.is_empty() || bytes.len() > MAX_MOBILE_IMAGE_SOURCE_BYTES {
        return None;
    }
    let mime = mime_hint
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .unwrap_or("image/png")
        .to_ascii_lowercase();
    Some((mime, bytes))
}

fn decode_base64_flexible(input: &str) -> Option<Vec<u8>> {
    if !input.bytes().any(|b| b.is_ascii_whitespace()) {
        if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(input) {
            return Some(bytes);
        }
        if let Ok(bytes) = base64::engine::general_purpose::URL_SAFE.decode(input) {
            return Some(bytes);
        }
        if let Ok(bytes) = base64::engine::general_purpose::STANDARD_NO_PAD.decode(input) {
            return Some(bytes);
        }
        if let Ok(bytes) = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(input) {
            return Some(bytes);
        }
        return None;
    }
    let compact: String = input.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    base64::engine::general_purpose::STANDARD
        .decode(&compact)
        .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(&compact))
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(&compact))
        .or_else(|_| base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(&compact))
        .ok()
}

fn content_digest_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(32);
    for byte in &digest[..16] {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn normalize_mime_type(mime_hint: &str, bytes: &[u8], is_svg: bool) -> String {
    if is_svg {
        return "image/svg+xml".to_owned();
    }
    if let Ok(format) = image::guess_format(bytes) {
        return match format {
            image::ImageFormat::Png => "image/png",
            image::ImageFormat::Jpeg => "image/jpeg",
            image::ImageFormat::WebP => "image/webp",
            image::ImageFormat::Gif => "image/gif",
            image::ImageFormat::Bmp => "image/bmp",
            _ => "image/png",
        }
        .to_owned();
    }
    let hint = mime_hint.trim().to_ascii_lowercase();
    if hint.starts_with("image/") {
        hint
    } else {
        "image/png".to_owned()
    }
}

fn image_format_from_mime(mime: &str) -> Option<image::ImageFormat> {
    match mime.trim().to_ascii_lowercase().as_str() {
        "image/png" => Some(image::ImageFormat::Png),
        "image/jpeg" | "image/jpg" => Some(image::ImageFormat::Jpeg),
        "image/webp" => Some(image::ImageFormat::WebP),
        "image/gif" => Some(image::ImageFormat::Gif),
        "image/bmp" => Some(image::ImageFormat::Bmp),
        _ => None,
    }
}

fn mime_extension(mime: &str) -> &'static str {
    match mime.trim().to_ascii_lowercase().as_str() {
        "image/jpeg" | "image/jpg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "image/bmp" => "bmp",
        "image/svg+xml" => "svg",
        _ => "png",
    }
}

fn path_to_file_uri(path: &Path) -> Option<String> {
    url::Url::from_file_path(path).ok().map(String::from)
}

fn ensure_private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

fn write_content_addressed_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Ok(meta) = std::fs::symlink_metadata(path)
        && !meta.file_type().is_symlink()
        && meta.file_type().is_file()
        && meta.len() == bytes.len() as u64
    {
        return Ok(());
    }
    let parent = path.parent().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "missing parent directory")
    })?;
    let pid = std::process::id();
    let seq = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("img");
    let tmp = parent.join(format!(".{file_name}.tmp.{pid}.{seq}"));
    if let Err(err) = std::fs::write(&tmp, bytes) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    if let Err(err) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        // Another concurrent worker may have won the race for the identical
        // content-addressed file.
        if let Ok(meta) = std::fs::symlink_metadata(path)
            && !meta.file_type().is_symlink()
            && meta.file_type().is_file()
            && meta.len() == bytes.len() as u64
        {
            return Ok(());
        }
        return Err(err);
    }
    Ok(())
}

fn remove_regular_cache_file(path: &Path) {
    if std::fs::symlink_metadata(path)
        .is_ok_and(|meta| !meta.file_type().is_symlink() && meta.file_type().is_file())
    {
        let _ = std::fs::remove_file(path);
    }
}

fn prune_stale_cache_dir(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut seen = BTreeSet::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if seen.insert(path.clone()) {
            remove_regular_cache_file(&path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use vibex_core::{
        AgentEventContentBlock, AgentEventRawExtension, ToolCallPayload, ToolCallStatus,
    };

    fn encode_solid_png(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
        let mut bytes = Vec::new();
        let img = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            width,
            height,
            image::Rgba(rgba),
        ));
        img.write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
            .expect("encode solid png");
        bytes
    }

    fn encode_solid_jpeg(width: u32, height: u32, rgb: [u8; 3]) -> Vec<u8> {
        let mut bytes = Vec::new();
        let img =
            DynamicImage::ImageRgb8(image::RgbImage::from_pixel(width, height, image::Rgb(rgb)));
        img.write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Jpeg)
            .expect("encode solid jpeg");
        bytes
    }

    #[test]
    fn large_image_downscales_thumbnail_off_thread_while_preserving_full_res_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        // 2048x1536 (4:3) JPEG -> thumbnail 512x384 while full-res stays 2048x1536!
        let jpeg = encode_solid_jpeg(2048, 1536, [200, 90, 30]);
        let b64 = base64::engine::general_purpose::STANDARD.encode(&jpeg);
        let source = RawInlineImageSource {
            label: "capture.jpg".to_owned(),
            mime_type: Some("image/jpeg".to_owned()),
            payload: b64,
        };

        let materialized = materialize_single_source_blocking(
            dir.path(),
            &source,
            MOBILE_TIMELINE_THUMBNAIL_MAX_EDGE_PX,
        )
        .expect("materialize 2048x1536 jpeg");

        assert_eq!((materialized.width, materialized.height), (2048, 1536));
        assert_eq!(
            (materialized.thumbnail_width, materialized.thumbnail_height),
            (512, 384)
        );
        assert!(materialized.thumbnail_uri.starts_with("file://"));
        assert!(materialized.full_uri.starts_with("file://"));
        assert!(!materialized.thumbnail_uri.starts_with("data:"));
        assert!(!materialized.full_uri.starts_with("data:"));
        assert_ne!(materialized.thumbnail_path, materialized.full_path);

        // Verify thumbnail file on disk is actually 512x384 and full file is 2048x1536.
        let thumb_dims = image::image_dimensions(&materialized.thumbnail_path).expect("thumb dims");
        let full_dims = image::image_dimensions(&materialized.full_path).expect("full dims");
        assert_eq!(thumb_dims, (512, 384));
        assert_eq!(full_dims, (2048, 1536));

        // Small image is never upscaled.
        let small = encode_solid_png(96, 64, [10, 20, 30, 255]);
        let small_data_uri = format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(&small)
        );
        let small_mat = materialize_single_source_blocking(
            dir.path(),
            &RawInlineImageSource {
                label: "icon.png".to_owned(),
                mime_type: Some("image/png".to_owned()),
                payload: small_data_uri,
            },
            MOBILE_TIMELINE_THUMBNAIL_MAX_EDGE_PX,
        )
        .expect("materialize small png");
        assert_eq!((small_mat.width, small_mat.height), (96, 64));
        assert_eq!(
            (small_mat.thumbnail_width, small_mat.thumbnail_height),
            (96, 64)
        );
        assert_eq!(
            small_mat.thumbnail_path, small_mat.full_path,
            "small upright raster reuses original file without redundant re-encode"
        );
    }

    #[test]
    fn extract_tool_call_image_sources_supports_base64_and_data_uri_blocks() {
        let png = encode_solid_png(16, 12, [10, 120, 240, 255]);
        let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
        let data_uri = format!("data:image/png;base64,{b64}");

        let block_b64 = AgentEventContentBlock::image_base64("first.png", "image/png", b64).0;
        let block_uri = AgentEventContentBlock::new_with_media(
            "image",
            "second.png",
            None,
            None,
            Some(data_uri),
        )
        .0;
        let block_text = AgentEventContentBlock::new("text", "ignored text").0;

        let payload = TimelinePayload::ToolCall(ToolCallPayload {
            tool_call_id: "tc-1".into(),
            tool_name: "read".into(),
            status: ToolCallStatus::Completed,
            summary: "Read first.png".into(),
            input_summary: None,
            output_summary: None,
            raw_extension: Some(AgentEventRawExtension::new(
                vec![block_text, block_b64, block_uri],
                None,
                None,
                Vec::new(),
                BTreeMap::new(),
                false,
            )),
        });

        let extracted = extract_tool_call_image_sources(&payload, Some("fallback.png"));
        assert_eq!(extracted.len(), 2);
        assert_eq!(extracted[0].label, "first.png");
        assert_eq!(extracted[0].mime_type.as_deref(), Some("image/png"));
        assert_eq!(extracted[1].label, "second.png");
        assert!(extracted[1].payload.starts_with("data:image/png;base64,"));
    }

    #[test]
    fn lru_cache_evicts_and_cleans_disk_files_on_eviction_and_session_switch() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut cache =
            MobileImageCache::with_limits(dir.path().to_path_buf(), 2, 10 * 1024 * 1024);

        let mk = |color: [u8; 3], name: &str| {
            let jpeg = encode_solid_jpeg(800, 600, color);
            let b64 = base64::engine::general_purpose::STANDARD.encode(&jpeg);
            materialize_single_source_blocking(
                dir.path(),
                &RawInlineImageSource {
                    label: name.to_owned(),
                    mime_type: Some("image/jpeg".to_owned()),
                    payload: b64,
                },
                MOBILE_TIMELINE_THUMBNAIL_MAX_EDGE_PX,
            )
            .expect("materialize")
        };

        let img_a = mk([200, 10, 10], "a.jpg");
        let img_b = mk([10, 200, 10], "b.jpg");
        let img_c = mk([10, 10, 200], "c.jpg");

        let key_a = MobileImageCacheKey::ActivityRow {
            session_id: "sess-1".into(),
            row_id: "row-a".into(),
            sequence: 1,
        };
        let key_b = MobileImageCacheKey::ActivityRow {
            session_id: "sess-1".into(),
            row_id: "row-b".into(),
            sequence: 2,
        };
        let key_c = MobileImageCacheKey::ActivityRow {
            session_id: "sess-1".into(),
            row_id: "row-c".into(),
            sequence: 3,
        };

        assert!(
            cache
                .insert(key_a.clone(), "sess-1".into(), vec![img_a.clone()])
                .is_empty()
        );
        assert!(
            cache
                .insert(key_b.clone(), "sess-1".into(), vec![img_b.clone()])
                .is_empty()
        );
        assert_eq!(cache.len(), 2);

        // Touch A so B becomes least recently used.
        assert!(cache.get_and_touch(&key_a).is_some());

        // Inserting C must evict B and remove B's files from disk.
        let evicted = cache.insert(key_c.clone(), "sess-1".into(), vec![img_c.clone()]);
        assert!(!evicted.is_empty());
        assert!(cache.get(&key_b).is_none());
        assert!(!img_b.full_path.exists());
        assert!(!img_b.thumbnail_path.exists());
        assert!(img_a.full_path.exists());
        assert!(img_c.full_path.exists());

        // Switching to sess-2 removes all sess-1 entries and cleans up their disk files.
        let gen_before = cache.generation();
        let removed = cache.retain_only_session(Some("sess-2"));
        assert!(!removed.is_empty());
        assert_eq!(cache.len(), 0);
        assert_eq!(cache.total_disk_bytes(), 0);
        assert_ne!(cache.generation(), gen_before);
        assert!(!img_a.full_path.exists());
        assert!(!img_a.thumbnail_path.exists());
        assert!(!img_c.full_path.exists());
        assert!(!img_c.thumbnail_path.exists());
    }

    #[tokio::test]
    async fn off_thread_materialization_respects_concurrency_cap_and_svg_passthrough() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cache = MobileImageCache::with_limits(dir.path().to_path_buf(), 8, 10 * 1024 * 1024);
        assert_eq!(
            cache.decode_semaphore().available_permits(),
            MAX_CONCURRENT_IMAGE_DECODES
        );

        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="640" height="320"><rect width="640" height="320" fill="#123456"/></svg>"##;
        let svg_b64 = base64::engine::general_purpose::STANDARD.encode(svg.as_bytes());
        let results = materialize_inline_images_off_thread(
            cache.cache_dir(),
            cache.decode_semaphore(),
            vec![RawInlineImageSource {
                label: "diagram.svg".to_owned(),
                mime_type: Some("image/svg+xml".to_owned()),
                payload: svg_b64,
            }],
            MOBILE_TIMELINE_THUMBNAIL_MAX_EDGE_PX,
        )
        .await;
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].mime_type, "image/svg+xml");
        assert_eq!((results[0].width, results[0].height), (640, 320));
        assert!(results[0].thumbnail_uri.starts_with("file://"));
        assert_eq!(
            cache.decode_semaphore().available_permits(),
            MAX_CONCURRENT_IMAGE_DECODES,
            "semaphore permits must be returned after off-thread decode finishes"
        );
    }
}
