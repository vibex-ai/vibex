//! The user's own background image: import, storage, and the layer that paints
//! it behind the workbench.
//!
//! The contract mirrors the sidebar's project icons, because it answers the same
//! questions. Only a content-addressed file name is persisted — never an
//! external path, never image bytes — and the image itself lives under the
//! runtime home's background directory. The name is the SHA-256 of the file, so
//! re-importing one image reuses one file, and replacing an image produces a new
//! name rather than invalidating a cached decode at the old one.
//!
//! A missing home, a malformed stored name, or a file that has been deleted is
//! not an error the reader has to see: resolution simply reports "no image" and
//! the workbench paints the theme's own page color again.

use std::collections::{HashMap, VecDeque};
use std::io::{Seek as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};

use gpui::{
    AnyElement, InteractiveElement as _, IntoElement, ObjectFit, ParentElement as _, Pixels, Size,
    Styled as _, StyledImage as _, div, img,
};
use sha2::{Digest, Sha256};
use vibex_desktop_model::{
    BACKGROUND_IMAGE_MAX_BLUR_PERCENT, BackgroundImageFit, BackgroundImageUiState,
    background_image_file_name_is_valid,
};

use crate::theme;

/// Directory under the runtime home that holds imported background images.
pub(crate) const BACKGROUND_IMAGE_DIRECTORY: &str = "backgrounds";

/// Subdirectory under [`BACKGROUND_IMAGE_DIRECTORY`] storing pre-blurred static
/// wallpaper variants keyed by content digest and blur percentage.
const BACKGROUND_IMAGE_BLUR_SUBDIRECTORY: &str = "blur";

/// Maximum edge length when generating a blurred wallpaper variant.
///
/// Gaussian blur removes high-frequency detail, so blurring a 1280 px proxy
/// looks identical to blurring a 5K original while keeping CPU time under a few
/// tens of milliseconds and peak memory well below 10 MiB.
const BACKGROUND_IMAGE_BLUR_MAX_EDGE: u32 = 1280;

/// Maximum Gaussian sigma (at `blur_percent == 100`) applied to the
/// [`BACKGROUND_IMAGE_BLUR_MAX_EDGE`] proxy image.
const BACKGROUND_IMAGE_BLUR_MAX_SIGMA: f32 = 32.0;

/// Minimum frosted blur strength used behind the docked left sidebar when
/// `sidebar_frosted_glass` is enabled alongside a sharp custom wallpaper.
pub(crate) const SIDEBAR_FROSTED_WALLPAPER_BLUR_PERCENT: u16 = 45;

/// JPEG quality used when encoding an opaque blurred wallpaper proxy.
const BACKGROUND_IMAGE_BLUR_JPEG_QUALITY: u8 = 88;

/// Subtle chroma lift applied to blurred glass wallpaper proxies so colors
/// remain luminous rather than turning muted grey behind translucent surfaces.
const GLASS_BACKDROP_SATURATION_BOOST: f32 = 1.22;

/// Gentle shadow floor applied to light-mode glass wallpaper proxies so deep
/// shadows in dark photography or illustrations do not bleed through as muddy
/// charcoal grey behind dark typography.
const LIGHT_GLASS_SHADOW_FLOOR: f32 = 0.14;

/// Cache filename revision tag for glass-enhanced blurred proxies.
const GLASS_BLUR_CACHE_VERSION: &str = "v2";

/// The largest source file the importer accepts.
///
/// A wallpaper is a photograph or a piece of artwork, so the ceiling is generous
/// next to the project icons' 16 MiB — but it is still a ceiling, because the
/// file is read and decoded on the way in.
const BACKGROUND_IMAGE_MAX_SOURCE_BYTES: u64 = 32 * 1024 * 1024;

/// The largest static image stored without resizing.
///
/// Covers full 8K (`7680×4320` ≈ 33.2 MP) untouched so normal wallpapers suffer
/// no generation loss. Larger static photos (such as 50–200 MP camera photos or
/// oversized illustrations) are automatically downscaled on import rather than
/// rejected.
const BACKGROUND_IMAGE_MAX_STORED_PIXELS: u64 = 40_000_000;

/// The largest width or height stored without resizing.
///
/// GPUI's wgpu sprite atlas refuses tiles exceeding the GPU's
/// `max_texture_dimension_2d` (commonly 8192 on downlevel/WebGL2-class GPUs).
/// Keeping stored wallpapers at or below 8192 pixels per edge prevents an
/// ultra-wide or tall image from importing cleanly and then failing to paint.
const BACKGROUND_IMAGE_MAX_STORED_EDGE: u32 = 8192;

/// Target maximum edge when downscaling an oversized static wallpaper.
///
/// 5120 pixels preserves crispness up to 5K displays while guaranteeing the
/// stored result stays well inside both the 40 MP pixel ceiling (at most 26.2 MP
/// for a 1:1 canvas) and the 8192-pixel GPU texture limit.
const BACKGROUND_IMAGE_DOWNSCALE_MAX_EDGE: u32 = 5120;

/// Hard decompression-bomb ceiling checked from image headers before decoding.
///
/// Accepts up to 250 MP (e.g. 200 MP smartphone photos or 16K artwork) for
/// downscaling, while rejecting pathological headers before any pixel buffer is
/// allocated.
const BACKGROUND_IMAGE_MAX_DECODE_PIXELS: u64 = 250_000_000;

/// Allocation limit passed to `image::ImageReader` when decoding an oversized
/// static image for downscaling (250 MP × 4 bytes/pixel ≈ 1 GiB).
const BACKGROUND_IMAGE_MAX_DECODE_ALLOC_BYTES: u64 = 1024 * 1024 * 1024;

/// JPEG quality used when encoding a downscaled opaque wallpaper.
const BACKGROUND_IMAGE_DOWNSCALE_JPEG_QUALITY: u8 = 90;

/// The largest animation the importer accepts, as pixels across every frame.
///
/// Every frame of an animation is decoded and kept — the image element decodes
/// the whole file once and loops the frames it holds — so the bound that matters
/// is the total, not the canvas: at four bytes a pixel this is 192 MiB of
/// decoded frames, which covers a 720p loop of about two seconds and is what
/// keeps an animated wallpaper from allocating like a video player.
const BACKGROUND_IMAGE_MAX_ANIMATION_PIXELS: u64 = 48_000_000;

/// Maps a sniffed image format to the canonical extension stored in the managed
/// background directory.
///
/// Only the raster/animated formats that GPUI's `img` element decodes (and that
/// [`vibex_desktop_model::BACKGROUND_IMAGE_EXTENSIONS`] allows) are accepted.
/// Determining the format from the file's magic bytes rather than the source
/// path's extension lets mislabeled files — such as a JPEG or WebP saved with a
/// `.png` extension — import cleanly, while keeping both the stored file name
/// and the animation budget check aligned with the real encoding.
fn canonical_extension(format: image::ImageFormat) -> Option<&'static str> {
    match format {
        image::ImageFormat::Png => Some("png"),
        image::ImageFormat::Jpeg => Some("jpg"),
        image::ImageFormat::WebP => Some("webp"),
        image::ImageFormat::Gif => Some("gif"),
        image::ImageFormat::Bmp => Some("bmp"),
        image::ImageFormat::Tiff => Some("tiff"),
        _ => None,
    }
}

/// Where the image stored as `file_name` lives.
pub(crate) fn path(home: &Path, file_name: &str) -> PathBuf {
    home.join(BACKGROUND_IMAGE_DIRECTORY).join(file_name)
}

/// Where the configured background image lives, if it is configured, correctly
/// named, and still on disk.
///
/// The stat is what makes a deleted file degrade to the theme's page color
/// instead of painting an empty surface. It runs when an appearance is applied
/// and once per frame while the workbench paints, which one `stat` covers
/// comfortably.
pub(crate) fn resolve(home: Option<&Path>, state: &BackgroundImageUiState) -> Option<PathBuf> {
    let file_name = state.file.as_deref()?;
    if !background_image_file_name_is_valid(file_name) {
        return None;
    }
    let path = path(home?, file_name);
    is_non_empty_file(&path).then_some(path)
}

static BACKGROUND_IMAGE_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn is_non_empty_file(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.len() > 0)
}

fn create_unique_sibling_temp(
    directory: &Path,
    prefix: &str,
) -> std::io::Result<(PathBuf, std::fs::File)> {
    let pid = std::process::id();
    for _ in 0..64 {
        let seq = BACKGROUND_IMAGE_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_path = directory.join(format!(".{prefix}.tmp.{pid}.{seq}"));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
        {
            Ok(file) => return Ok((tmp_path, file)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "could not allocate unique temp file for background image",
    ))
}

fn rename_replacing_file(from: &Path, to: &Path) -> std::io::Result<()> {
    match std::fs::rename(from, to) {
        Ok(()) => Ok(()),
        #[cfg(windows)]
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::PermissionDenied
            ) && std::fs::symlink_metadata(to).is_ok_and(|meta| !meta.is_dir()) =>
        {
            std::fs::remove_file(to)?;
            std::fs::rename(from, to)
        }
        Err(error) => Err(error),
    }
}

/// Imports `source` into the managed background directory and returns the file
/// name it is stored under.
///
/// Normal-sized wallpapers keep their original bytes and format: no generation
/// loss and no large PNG standing in for a JPEG. Oversized static images (over
/// 40 MP or wider/taller than 8192 px, up to 250 MP) are automatically scaled
/// down to fit within 5120 px so they upload cleanly to the GPU instead of
/// failing import. Equal stored content reuses one file, and writes land
/// through a temporary name so a failed import never leaves a half-written
/// image behind.
///
/// An animation — GIF or animated WebP — is stored untouched and loops as the
/// wallpaper, which is why its frames are counted here: the renderer decodes
/// every frame of the file and keeps them, so the budget has to be checked
/// before the file is accepted rather than when it is painted.
pub(crate) fn import(source: &Path, home: &Path) -> Result<String, String> {
    import_with_limits(
        source,
        home,
        BACKGROUND_IMAGE_MAX_STORED_PIXELS,
        BACKGROUND_IMAGE_MAX_STORED_EDGE,
        BACKGROUND_IMAGE_DOWNSCALE_MAX_EDGE,
        BACKGROUND_IMAGE_MAX_DECODE_PIXELS,
    )
}

/// A `Read + Seek` wrapper that caps reads at a fixed byte offset from 0 so
/// decoders cannot read unboundedly if an open file grows concurrently.
struct BoundedSeekReader<R> {
    inner: R,
    pos: u64,
    limit: u64,
}

impl<R> BoundedSeekReader<R> {
    fn new(inner: R, limit: u64) -> Self {
        Self {
            inner,
            pos: 0,
            limit,
        }
    }
}

impl<R: std::io::Read> std::io::Read for BoundedSeekReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let remaining = self.limit.saturating_sub(self.pos);
        if remaining == 0 {
            return Ok(0);
        }
        let max_len = usize::try_from(remaining)
            .unwrap_or(usize::MAX)
            .min(buf.len());
        let read = self.inner.read(&mut buf[..max_len])?;
        self.pos = self.pos.saturating_add(read as u64);
        Ok(read)
    }
}

impl<R: std::io::Seek> std::io::Seek for BoundedSeekReader<R> {
    fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
        let next = match pos {
            std::io::SeekFrom::Start(offset) => offset,
            std::io::SeekFrom::Current(delta) => {
                self.pos.checked_add_signed(delta).ok_or_else(|| {
                    std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "invalid seek to a negative or overflowing position",
                    )
                })?
            }
            std::io::SeekFrom::End(delta) => {
                let raw_end = self.inner.seek(std::io::SeekFrom::End(0))?;
                let bounded_end = raw_end.min(self.limit);
                bounded_end.checked_add_signed(delta).ok_or_else(|| {
                    std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "invalid seek to a negative or overflowing position",
                    )
                })?
            }
        };
        let actual = self.inner.seek(std::io::SeekFrom::Start(next))?;
        self.pos = actual;
        Ok(actual)
    }
}

fn open_verified_source_file(source: &Path) -> Result<std::fs::File, String> {
    let pre_meta = std::fs::metadata(source)
        .map_err(|error| format!("could not read the selected file: {error}"))?;
    if !pre_meta.is_file() {
        return Err("the selected path is not a file".to_string());
    }
    if pre_meta.len() > BACKGROUND_IMAGE_MAX_SOURCE_BYTES {
        return Err("the selected image is larger than 32 MB".to_string());
    }

    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options
        .open(source)
        .map_err(|error| format!("could not read the selected file: {error}"))?;
    let opened_meta = file
        .metadata()
        .map_err(|error| format!("could not read the selected file: {error}"))?;
    if !opened_meta.is_file() {
        return Err("the selected path is not a file".to_string());
    }
    if opened_meta.len() > BACKGROUND_IMAGE_MAX_SOURCE_BYTES {
        return Err("the selected image is larger than 32 MB".to_string());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if (pre_meta.dev(), pre_meta.ino()) != (opened_meta.dev(), opened_meta.ino()) {
            return Err(
                "could not read the selected file: source changed during import".to_string(),
            );
        }
    }
    Ok(file)
}

fn import_with_limits(
    source: &Path,
    home: &Path,
    max_stored_pixels: u64,
    max_stored_edge: u32,
    downscale_max_edge: u32,
    max_decode_pixels: u64,
) -> Result<String, String> {
    let mut file = open_verified_source_file(source)?;
    let mut reader = image::ImageReader::new(std::io::BufReader::new(BoundedSeekReader::new(
        &mut file,
        BACKGROUND_IMAGE_MAX_SOURCE_BYTES,
    )))
    .with_guessed_format()
    .map_err(|error| format!("could not read the selected file: {error}"))?;
    reader.limits(decode_limits());
    let Some(format) = reader.format() else {
        return Err("choose a PNG, JPEG, WebP, GIF, BMP, or TIFF image".to_string());
    };
    let Some(extension) = canonical_extension(format) else {
        return Err("choose a PNG, JPEG, WebP, GIF, BMP, or TIFF image".to_string());
    };
    let (width, height) = reader
        .into_dimensions()
        .map_err(|error| format!("unsupported or invalid image: {error}"))?;
    let Some(pixels) = u64::from(width).checked_mul(u64::from(height)) else {
        return Err("the selected image dimensions are too large".to_string());
    };
    if width == 0 || height == 0 || pixels > max_decode_pixels {
        return Err("the selected image dimensions are too large".to_string());
    }

    file.rewind()
        .map_err(|error| format!("could not read the selected file: {error}"))?;
    let animated_frames = animation_frames_from_reader(
        std::io::BufReader::new(BoundedSeekReader::new(
            &mut file,
            BACKGROUND_IMAGE_MAX_SOURCE_BYTES,
        )),
        format,
    );
    if let Some(frames) = animated_frames {
        let total = pixels.checked_mul(u64::from(frames));
        if width > max_stored_edge
            || height > max_stored_edge
            || total.is_none_or(|pixels| pixels > BACKGROUND_IMAGE_MAX_ANIMATION_PIXELS)
        {
            return Err(
                "the animation is too large to loop as a wallpaper: shorten it, or scale it to \
                 about 720p"
                    .to_string(),
            );
        }
    }

    let needs_downscale = animated_frames.is_none()
        && (pixels > max_stored_pixels || width > max_stored_edge || height > max_stored_edge);
    if needs_downscale {
        file.rewind()
            .map_err(|error| format!("could not read the selected file: {error}"))?;
        let (encoded, stored_extension) = decode_and_downscale_from_reader(
            std::io::BufReader::new(BoundedSeekReader::new(
                &mut file,
                BACKGROUND_IMAGE_MAX_SOURCE_BYTES,
            )),
            format,
            downscale_max_edge,
        )?;
        let digest = format!("{:x}", Sha256::digest(&encoded));
        return install_bytes(home, &digest, stored_extension, &encoded);
    }

    file.rewind()
        .map_err(|error| format!("could not read the selected file: {error}"))?;
    install_copy_from_reader(
        home,
        extension,
        &mut file,
        BACKGROUND_IMAGE_MAX_SOURCE_BYTES,
    )
}

fn decode_limits() -> image::Limits {
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(BACKGROUND_IMAGE_MAX_DECODE_ALLOC_BYTES);
    limits
}

fn install_copy_from_reader<R: std::io::Read>(
    home: &Path,
    extension: &str,
    reader: &mut R,
    max_source_bytes: u64,
) -> Result<String, String> {
    let directory = home.join(BACKGROUND_IMAGE_DIRECTORY);
    std::fs::create_dir_all(&directory)
        .map_err(|error| format!("could not create background image storage: {error}"))?;
    let (temporary, mut dest_file) = create_unique_sibling_temp(&directory, "import")
        .map_err(|error| format!("could not store the background image: {error}"))?;

    let mut hasher = Sha256::new();
    let mut total_bytes: u64 = 0;
    let mut buffer = [0u8; 64 * 1024];
    let copy_result: Result<(), String> = (|| {
        loop {
            let read = match reader.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => read,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(format!("could not read the selected file: {error}")),
            };
            total_bytes = total_bytes.saturating_add(read as u64);
            if total_bytes > max_source_bytes {
                return Err("the selected image is larger than 32 MB".to_string());
            }
            let chunk = &buffer[..read];
            hasher.update(chunk);
            dest_file
                .write_all(chunk)
                .map_err(|error| format!("could not store the background image: {error}"))?;
        }
        if total_bytes == 0 {
            return Err("could not read the selected file: source became empty".to_string());
        }
        dest_file
            .sync_all()
            .map_err(|error| format!("could not store the background image: {error}"))?;
        Ok(())
    })();
    drop(dest_file);
    if let Err(error) = copy_result {
        let _ = std::fs::remove_file(&temporary);
        return Err(error);
    }

    let digest = format!("{:x}", hasher.finalize());
    let file_name = format!("{digest}.{extension}");
    let destination = directory.join(&file_name);
    if is_non_empty_file(&destination) {
        let _ = std::fs::remove_file(&temporary);
    } else if let Err(error) = rename_replacing_file(&temporary, &destination) {
        let _ = std::fs::remove_file(&temporary);
        return Err(format!("could not install the background image: {error}"));
    }
    Ok(file_name)
}

fn install_bytes(
    home: &Path,
    digest: &str,
    extension: &str,
    bytes: &[u8],
) -> Result<String, String> {
    let file_name = format!("{digest}.{extension}");
    let directory = home.join(BACKGROUND_IMAGE_DIRECTORY);
    std::fs::create_dir_all(&directory)
        .map_err(|error| format!("could not create background image storage: {error}"))?;
    let destination = directory.join(&file_name);
    if !is_non_empty_file(&destination) {
        let (temporary, mut dest_file) = create_unique_sibling_temp(&directory, digest)
            .map_err(|error| format!("could not store the background image: {error}"))?;
        let write_result = dest_file
            .write_all(bytes)
            .and_then(|()| dest_file.sync_all());
        drop(dest_file);
        if let Err(error) = write_result {
            let _ = std::fs::remove_file(&temporary);
            return Err(format!("could not store the background image: {error}"));
        }
        if let Err(error) = rename_replacing_file(&temporary, &destination) {
            let _ = std::fs::remove_file(&temporary);
            return Err(format!("could not install the background image: {error}"));
        }
    }
    Ok(file_name)
}

fn decode_and_downscale_from_reader<R: std::io::BufRead + std::io::Seek>(
    buffered: R,
    format: image::ImageFormat,
    max_edge: u32,
) -> Result<(Vec<u8>, &'static str), String> {
    use image::ImageDecoder as _;

    let mut reader = image::ImageReader::with_format(buffered, format);
    reader.limits(decode_limits());

    let mut decoder = reader
        .into_decoder()
        .map_err(|error| format!("unsupported or invalid image: {error}"))?;
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut decoded = image::DynamicImage::from_decoder(decoder)
        .map_err(|error| format!("could not decode the selected image: {error}"))?;
    decoded.apply_orientation(orientation);

    let resized = decoded.resize(max_edge, max_edge, image::imageops::FilterType::Triangle);
    encode_downscaled(&resized)
}

fn has_transparency(image: &image::DynamicImage) -> bool {
    if !image.color().has_alpha() {
        return false;
    }
    if let Some(rgba) = image.as_rgba8() {
        rgba.pixels().any(|pixel| pixel[3] < u8::MAX)
    } else {
        image.to_rgba8().pixels().any(|pixel| pixel[3] < u8::MAX)
    }
}

fn encode_downscaled(image: &image::DynamicImage) -> Result<(Vec<u8>, &'static str), String> {
    let mut bytes = Vec::new();
    if has_transparency(image) {
        image
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .map_err(|error| format!("could not encode the resized background image: {error}"))?;
        Ok((bytes, "png"))
    } else {
        let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(
            &mut bytes,
            BACKGROUND_IMAGE_DOWNSCALE_JPEG_QUALITY,
        );
        if let Some(rgb) = image.as_rgb8() {
            encoder.encode_image(rgb).map_err(|error| {
                format!("could not encode the resized background image: {error}")
            })?;
        } else {
            let rgb = image.to_rgb8();
            encoder.encode_image(&rgb).map_err(|error| {
                format!("could not encode the resized background image: {error}")
            })?;
        }
        Ok((bytes, "jpg"))
    }
}

/// How many frames `source` holds, when it holds an animation at all.
///
/// GIF and WebP are the two formats the image element loops; every other
/// accepted format (and a single-frame GIF or static WebP) is a single still
/// and reports `None`. The frames are decoded to count them, on the import's
/// own task rather than the UI thread, and each one is dropped as it is
/// counted.
fn animation_frames_from_reader<R: std::io::BufRead + std::io::Seek>(
    reader: R,
    format: image::ImageFormat,
) -> Option<u32> {
    use image::AnimationDecoder as _;

    let frames = match format {
        image::ImageFormat::Gif => image::codecs::gif::GifDecoder::new(reader)
            .ok()?
            .into_frames()
            .count(),
        image::ImageFormat::WebP => {
            let decoder = image::codecs::webp::WebPDecoder::new(reader).ok()?;
            if !decoder.has_animation() {
                return None;
            }
            decoder.into_frames().count()
        }
        _ => return None,
    };
    (frames > 1).then(|| u32::try_from(frames).ok()).flatten()
}

fn animation_frames(source: &Path, format: image::ImageFormat) -> Option<u32> {
    let file = std::fs::File::open(source).ok()?;
    animation_frames_from_reader(std::io::BufReader::new(file), format)
}

/// The SHA-256 of a file's bytes, read in chunks so a large wallpaper never has
/// to be held in memory to be named.
#[cfg(test)]
fn file_digest(source: &Path) -> Result<String, String> {
    let mut file = std::fs::File::open(source)
        .map_err(|error| format!("could not read the selected file: {error}"))?;
    let mut hasher = Sha256::new();
    std::io::copy(&mut file, &mut hasher)
        .map_err(|error| format!("could not read the selected file: {error}"))?;
    Ok(format!("{:x}", hasher.finalize()))
}

/// How the stored image is fitted to the window.
pub(crate) fn object_fit(fit: BackgroundImageFit) -> ObjectFit {
    match fit {
        BackgroundImageFit::Cover => ObjectFit::Cover,
        BackgroundImageFit::Contain => ObjectFit::Contain,
        BackgroundImageFit::Fill => ObjectFit::Fill,
    }
}

/// Upper bound on settled (`Ready` / `Unsupported`) blur cache entries kept in
/// memory across `(home, file_name, blur_percent)` slider positions. In-flight
/// `Pending` entries are never evicted.
const MAX_BLUR_CACHE_ENTRIES: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct BlurCacheKey {
    home: PathBuf,
    file_name: String,
    blur_percent: u16,
    is_dark: bool,
}

#[derive(Debug, Clone)]
enum BlurCacheEntry {
    Pending,
    Ready(PathBuf),
    Unsupported,
}

#[derive(Default)]
struct BlurCache {
    entries: HashMap<BlurCacheKey, BlurCacheEntry>,
    settled_order: VecDeque<BlurCacheKey>,
}

impl BlurCache {
    fn settled_count(&self) -> usize {
        self.entries
            .values()
            .filter(|entry| !matches!(entry, BlurCacheEntry::Pending))
            .count()
    }

    fn insert_pending(&mut self, key: BlurCacheKey) -> bool {
        if self.entries.contains_key(&key) {
            return false;
        }
        self.entries.insert(key, BlurCacheEntry::Pending);
        true
    }

    fn insert_settled(&mut self, key: BlurCacheKey, entry: BlurCacheEntry) {
        debug_assert!(!matches!(entry, BlurCacheEntry::Pending));
        let already_settled = self
            .entries
            .get(&key)
            .is_some_and(|existing| !matches!(existing, BlurCacheEntry::Pending));
        if already_settled {
            self.settled_order.retain(|existing| existing != &key);
        }

        let target_limit = if already_settled {
            MAX_BLUR_CACHE_ENTRIES
        } else {
            MAX_BLUR_CACHE_ENTRIES.saturating_sub(1)
        };
        while self.settled_count() > target_limit {
            let Some(oldest) = self.settled_order.pop_front() else {
                if let Some(evict_key) = self
                    .entries
                    .iter()
                    .find(|(k, v)| *k != &key && !matches!(v, BlurCacheEntry::Pending))
                    .map(|(k, _)| k.clone())
                {
                    self.entries.remove(&evict_key);
                } else {
                    break;
                }
                continue;
            };
            if oldest == key {
                continue;
            }
            if matches!(
                self.entries.get(&oldest),
                Some(BlurCacheEntry::Ready(_) | BlurCacheEntry::Unsupported)
            ) {
                self.entries.remove(&oldest);
            }
        }

        self.entries.insert(key.clone(), entry);
        self.settled_order.push_back(key);
    }

    fn remove_entry(&mut self, key: &BlurCacheKey) {
        if let Some(removed) = self.entries.remove(key)
            && !matches!(removed, BlurCacheEntry::Pending)
        {
            self.settled_order.retain(|existing| existing != key);
        }
    }

    fn remove_if_pending(&mut self, key: &BlurCacheKey) {
        if matches!(self.entries.get(key), Some(BlurCacheEntry::Pending)) {
            self.entries.remove(key);
        }
    }
}

fn lock_mutex_recover<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn blur_cache() -> &'static Mutex<BlurCache> {
    static CACHE: OnceLock<Mutex<BlurCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(BlurCache::default()))
}

fn lock_blur_cache() -> MutexGuard<'static, BlurCache> {
    lock_mutex_recover(blur_cache())
}

struct BlurPendingGuard {
    key: BlurCacheKey,
    settled: bool,
}

impl BlurPendingGuard {
    fn settle(mut self, entry: BlurCacheEntry) {
        self.settled = true;
        lock_blur_cache().insert_settled(self.key.clone(), entry);
    }
}

impl Drop for BlurPendingGuard {
    fn drop(&mut self) {
        if !self.settled {
            lock_blur_cache().remove_if_pending(&self.key);
        }
    }
}

/// Converts a normalized blur percentage (`0..=100`) to Gaussian sigma on the
/// [`BACKGROUND_IMAGE_BLUR_MAX_EDGE`] proxy canvas.
pub(crate) fn blur_sigma(blur_percent: u16) -> f32 {
    let clamped = blur_percent.min(BACKGROUND_IMAGE_MAX_BLUR_PERCENT);
    if clamped == 0 {
        0.0
    } else {
        (f32::from(clamped) / f32::from(BACKGROUND_IMAGE_MAX_BLUR_PERCENT))
            * BACKGROUND_IMAGE_BLUR_MAX_SIGMA
    }
}

/// Effective blur percentage for the docked left sidebar over a custom
/// wallpaper.
pub(crate) fn effective_sidebar_blur_percent(
    state: &BackgroundImageUiState,
    sidebar_frosted_glass: bool,
) -> u16 {
    let base = state.blur_percent.min(BACKGROUND_IMAGE_MAX_BLUR_PERCENT);
    if sidebar_frosted_glass {
        base.max(SIDEBAR_FROSTED_WALLPAPER_BLUR_PERCENT)
    } else {
        base
    }
}

fn glass_tone_tag(is_dark: bool) -> &'static str {
    if is_dark { "d" } else { "l" }
}

fn blurred_cache_candidates(
    home: &Path,
    file_name: &str,
    blur_percent: u16,
    is_dark: bool,
) -> Option<[PathBuf; 2]> {
    let blur_percent = blur_percent.min(BACKGROUND_IMAGE_MAX_BLUR_PERCENT);
    if blur_percent == 0 || !background_image_file_name_is_valid(file_name) {
        return None;
    }
    let (digest, _) = file_name.rsplit_once('.')?;
    let tone = glass_tone_tag(is_dark);
    let dir = home
        .join(BACKGROUND_IMAGE_DIRECTORY)
        .join(BACKGROUND_IMAGE_BLUR_SUBDIRECTORY);
    Some([
        dir.join(format!(
            "{digest}-b{blur_percent}-{tone}-{GLASS_BLUR_CACHE_VERSION}.jpg"
        )),
        dir.join(format!(
            "{digest}-b{blur_percent}-{tone}-{GLASS_BLUR_CACHE_VERSION}.png"
        )),
    ])
}

/// Returns an already-generated blurred wallpaper path if it is cached in
/// memory or on disk, without blocking the UI thread.
pub(crate) fn resolve_blurred_cached(
    home: &Path,
    file_name: &str,
    blur_percent: u16,
    is_dark: bool,
) -> Option<PathBuf> {
    let blur_percent = blur_percent.min(BACKGROUND_IMAGE_MAX_BLUR_PERCENT);
    if blur_percent == 0 || !background_image_file_name_is_valid(file_name) {
        return None;
    }
    let key = BlurCacheKey {
        home: home.to_path_buf(),
        file_name: file_name.to_string(),
        blur_percent,
        is_dark,
    };
    {
        let mut cache = lock_blur_cache();
        match cache.entries.get(&key) {
            Some(BlurCacheEntry::Ready(path)) if is_non_empty_file(path) => {
                return Some(path.clone());
            }
            Some(BlurCacheEntry::Ready(_)) => {
                cache.remove_entry(&key);
            }
            Some(BlurCacheEntry::Pending | BlurCacheEntry::Unsupported) => return None,
            None => {}
        }
    }
    let candidates = blurred_cache_candidates(home, file_name, blur_percent, is_dark)?;
    for candidate in candidates {
        if is_non_empty_file(&candidate) {
            lock_blur_cache().insert_settled(key, BlurCacheEntry::Ready(candidate.clone()));
            return Some(candidate);
        }
    }
    None
}

/// Claims a one-shot slot to generate a blurred variant off the UI thread.
///
/// Returns `true` only when the variant is neither ready on disk, already in
/// flight, nor known to be unsupported (such as an animated GIF/WebP).
pub(crate) fn claim_blur_generation(
    home: &Path,
    file_name: &str,
    blur_percent: u16,
    is_dark: bool,
) -> bool {
    let blur_percent = blur_percent.min(BACKGROUND_IMAGE_MAX_BLUR_PERCENT);
    if blur_percent == 0 || !background_image_file_name_is_valid(file_name) {
        return false;
    }
    if resolve_blurred_cached(home, file_name, blur_percent, is_dark).is_some() {
        return false;
    }
    let key = BlurCacheKey {
        home: home.to_path_buf(),
        file_name: file_name.to_string(),
        blur_percent,
        is_dark,
    };
    lock_blur_cache().insert_pending(key)
}

/// Enhances a blurred wallpaper proxy for translucent glass compositing:
/// gently boosts chroma to counter neutral-veil desaturation, and in light mode
/// lifts deep shadows slightly so dark areas soften instead of muddying.
fn enhance_glass_backdrop(image: image::DynamicImage, is_dark: bool) -> image::DynamicImage {
    fn adjust_rgb(r: u8, g: u8, b: u8, is_dark: bool) -> [u8; 3] {
        let rf = f32::from(r) / 255.0;
        let gf = f32::from(g) / 255.0;
        let bf = f32::from(b) / 255.0;
        let luma = 0.2126 * rf + 0.7152 * gf + 0.0722 * bf;
        let mut channels = [
            (luma + (rf - luma) * GLASS_BACKDROP_SATURATION_BOOST).clamp(0.0, 1.0),
            (luma + (gf - luma) * GLASS_BACKDROP_SATURATION_BOOST).clamp(0.0, 1.0),
            (luma + (bf - luma) * GLASS_BACKDROP_SATURATION_BOOST).clamp(0.0, 1.0),
        ];
        if !is_dark {
            for channel in &mut channels {
                *channel = LIGHT_GLASS_SHADOW_FLOOR + *channel * (1.0 - LIGHT_GLASS_SHADOW_FLOOR);
            }
        }
        [
            (channels[0] * 255.0).round().clamp(0.0, 255.0) as u8,
            (channels[1] * 255.0).round().clamp(0.0, 255.0) as u8,
            (channels[2] * 255.0).round().clamp(0.0, 255.0) as u8,
        ]
    }

    if has_transparency(&image) {
        let mut rgba = image.to_rgba8();
        for pixel in rgba.pixels_mut() {
            let [r, g, b] = adjust_rgb(pixel[0], pixel[1], pixel[2], is_dark);
            pixel[0] = r;
            pixel[1] = g;
            pixel[2] = b;
        }
        image::DynamicImage::ImageRgba8(rgba)
    } else {
        let mut rgb = image.to_rgb8();
        for pixel in rgb.pixels_mut() {
            let [r, g, b] = adjust_rgb(pixel[0], pixel[1], pixel[2], is_dark);
            pixel[0] = r;
            pixel[1] = g;
            pixel[2] = b;
        }
        image::DynamicImage::ImageRgb8(rgb)
    }
}

/// Generates and atomically caches a blurred proxy for a static wallpaper.
///
/// Intended to run on a background worker thread. Animated wallpapers return
/// `None` and are marked unsupported so they continue playing smoothly as-is.
pub(crate) fn generate_blurred(
    home: &Path,
    file_name: &str,
    blur_percent: u16,
    is_dark: bool,
) -> Option<PathBuf> {
    let blur_percent = blur_percent.min(BACKGROUND_IMAGE_MAX_BLUR_PERCENT);
    if blur_percent == 0 || !background_image_file_name_is_valid(file_name) {
        return None;
    }
    let key = BlurCacheKey {
        home: home.to_path_buf(),
        file_name: file_name.to_string(),
        blur_percent,
        is_dark,
    };
    let guard = BlurPendingGuard {
        key,
        settled: false,
    };

    let candidates = blurred_cache_candidates(home, file_name, blur_percent, is_dark)?;
    for candidate in &candidates {
        if is_non_empty_file(candidate) {
            guard.settle(BlurCacheEntry::Ready(candidate.clone()));
            return Some(candidate.clone());
        }
    }

    let source = path(home, file_name);
    if !source.is_file() {
        guard.settle(BlurCacheEntry::Unsupported);
        return None;
    }

    let Ok(file) = std::fs::File::open(&source) else {
        guard.settle(BlurCacheEntry::Unsupported);
        return None;
    };
    let Ok(mut reader) =
        image::ImageReader::new(std::io::BufReader::new(file)).with_guessed_format()
    else {
        guard.settle(BlurCacheEntry::Unsupported);
        return None;
    };
    reader.limits(decode_limits());
    let Some(format) = reader.format() else {
        guard.settle(BlurCacheEntry::Unsupported);
        return None;
    };
    if animation_frames(&source, format).is_some() {
        guard.settle(BlurCacheEntry::Unsupported);
        return None;
    }

    use image::ImageDecoder as _;
    let Ok(mut decoder) = reader.into_decoder() else {
        guard.settle(BlurCacheEntry::Unsupported);
        return None;
    };
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let Ok(mut decoded) = image::DynamicImage::from_decoder(decoder) else {
        guard.settle(BlurCacheEntry::Unsupported);
        return None;
    };
    decoded.apply_orientation(orientation);

    let proxy = if decoded.width() > BACKGROUND_IMAGE_BLUR_MAX_EDGE
        || decoded.height() > BACKGROUND_IMAGE_BLUR_MAX_EDGE
    {
        decoded.resize(
            BACKGROUND_IMAGE_BLUR_MAX_EDGE,
            BACKGROUND_IMAGE_BLUR_MAX_EDGE,
            image::imageops::FilterType::Triangle,
        )
    } else {
        decoded
    };

    let blurred = enhance_glass_backdrop(proxy.fast_blur(blur_sigma(blur_percent)), is_dark);
    let Ok((encoded, extension)) = encode_blurred(&blurred) else {
        guard.settle(BlurCacheEntry::Unsupported);
        return None;
    };

    let (digest, _) = file_name.rsplit_once('.')?;
    let tone = glass_tone_tag(is_dark);
    let directory = home
        .join(BACKGROUND_IMAGE_DIRECTORY)
        .join(BACKGROUND_IMAGE_BLUR_SUBDIRECTORY);
    if std::fs::create_dir_all(&directory).is_err() {
        return None;
    }
    let stem = format!("{digest}-b{blur_percent}-{tone}-{GLASS_BLUR_CACHE_VERSION}");
    let destination = directory.join(format!("{stem}.{extension}"));
    if !is_non_empty_file(&destination) {
        let Ok((temporary, mut file)) = create_unique_sibling_temp(&directory, &stem) else {
            return None;
        };
        let write_result = file.write_all(&encoded).and_then(|()| file.sync_all());
        drop(file);
        if write_result.is_err() {
            let _ = std::fs::remove_file(&temporary);
            return None;
        }
        if rename_replacing_file(&temporary, &destination).is_err() {
            let _ = std::fs::remove_file(&temporary);
            if !is_non_empty_file(&destination) {
                return None;
            }
        }
    }

    guard.settle(BlurCacheEntry::Ready(destination.clone()));
    Some(destination)
}

fn encode_blurred(image: &image::DynamicImage) -> Result<(Vec<u8>, &'static str), String> {
    let mut bytes = Vec::new();
    if has_transparency(image) {
        image
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .map_err(|error| format!("could not encode the blurred background image: {error}"))?;
        Ok((bytes, "png"))
    } else {
        let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(
            &mut bytes,
            BACKGROUND_IMAGE_BLUR_JPEG_QUALITY,
        );
        if let Some(rgb) = image.as_rgb8() {
            encoder.encode_image(rgb).map_err(|error| {
                format!("could not encode the blurred background image: {error}")
            })?;
        } else {
            let rgb = image.to_rgb8();
            encoder.encode_image(&rgb).map_err(|error| {
                format!("could not encode the blurred background image: {error}")
            })?;
        }
        Ok((bytes, "jpg"))
    }
}

/// The element id the wallpaper image paints under.
///
/// It is what an animated GIF or WebP needs to loop: the frame cursor lives in
/// an element's own state, and an element that declares no id has nowhere to
/// keep one — it would paint its first frame forever. The loop stops on its own
/// while the window is inactive or the reader asked for reduced motion. The
/// thumbnail in the settings page is a different element and takes no id, so a
/// preview stays a still.
pub(crate) const WALLPAPER_IMAGE_ELEMENT_ID: &str = "workbench-background-image";

/// The wallpaper image itself: the stored file, fitted to the space it is given.
fn wallpaper_image(state: &BackgroundImageUiState, path: &Path) -> gpui::Stateful<gpui::Img> {
    img(path.to_path_buf())
        .id(WALLPAPER_IMAGE_ELEMENT_ID)
        .absolute()
        .inset_0()
        .size_full()
        .object_fit(object_fit(state.fit))
}

/// The image and its readability veil, painted over the window's opaque plate.
///
/// This is the first child of the workbench, so it paints behind every surface.
/// The image covers the plate; the veil over it is what keeps the text on those
/// surfaces legible over any wallpaper. A `Contain` fit letterboxes, and the
/// letterbox shows the plate under the veil — which is the same page color the
/// veil is mixed from, so the bars read as part of the page rather than as a
/// frame around the image.
pub(crate) fn wallpaper_layer(
    state: &BackgroundImageUiState,
    path: &Path,
    is_dark: bool,
) -> AnyElement {
    div()
        .absolute()
        .inset_0()
        .overflow_hidden()
        .child(wallpaper_image(state, path))
        .child(
            div()
                .absolute()
                .inset_0()
                .bg(theme::wallpaper_veil(is_dark, state.dim_percent)),
        )
        .into_any_element()
}

/// Element id for the sidebar's clipped blurred wallpaper layer.
pub(crate) const SIDEBAR_WALLPAPER_IMAGE_ELEMENT_ID: &str = "workbench-sidebar-background-image";

/// Renders a viewport-aligned blurred wallpaper behind the docked left sidebar
/// so the sidebar shows frosted glass over a sharp (or lighter-blurred) custom
/// wallpaper with pixel-exact alignment across the sidebar seam.
pub(crate) fn sidebar_frosted_wallpaper_layer(
    state: &BackgroundImageUiState,
    blurred_path: &Path,
    viewport: Size<Pixels>,
    is_dark: bool,
) -> AnyElement {
    div()
        .absolute()
        .top_0()
        .left_0()
        .w(viewport.width)
        .h(viewport.height)
        .overflow_hidden()
        .child(
            img(blurred_path.to_path_buf())
                .id(SIDEBAR_WALLPAPER_IMAGE_ELEMENT_ID)
                .absolute()
                .inset_0()
                .size_full()
                .object_fit(object_fit(state.fit)),
        )
        .child(
            div()
                .absolute()
                .inset_0()
                .bg(theme::wallpaper_veil(is_dark, state.dim_percent)),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tiny valid PNG, written through the `image` crate so the fixture is a
    /// real decodable image rather than a hand-copied byte blob.
    fn write_png(directory: &Path, name: &str, width: u32, height: u32) -> PathBuf {
        write_png_in_color(directory, name, width, height, [10, 20, 30, 255])
    }

    fn write_png_in_color(
        directory: &Path,
        name: &str,
        width: u32,
        height: u32,
        color: [u8; 4],
    ) -> PathBuf {
        let path = directory.join(name);
        let image = image::RgbaImage::from_pixel(width, height, image::Rgba(color));
        image
            .save_with_format(&path, image::ImageFormat::Png)
            .unwrap();
        path
    }

    /// A real animated GIF: `frames` frames that each differ by one pixel, so a
    /// decoder cannot collapse them into a still.
    fn write_animated_gif(
        directory: &Path,
        name: &str,
        width: u32,
        height: u32,
        frames: u32,
    ) -> PathBuf {
        let path = directory.join(name);
        let file = std::fs::File::create(&path).unwrap();
        let mut encoder = image::codecs::gif::GifEncoder::new(std::io::BufWriter::new(file));
        encoder
            .set_repeat(image::codecs::gif::Repeat::Infinite)
            .unwrap();
        for index in 0..frames {
            let pixel = image::Rgba([index as u8, 20, 30, 255]);
            let frame = image::RgbaImage::from_pixel(width, height, pixel);
            encoder
                .encode_frame(image::Frame::from_parts(
                    frame,
                    0,
                    0,
                    image::Delay::from_numer_denom_ms(40, 1),
                ))
                .unwrap();
        }
        drop(encoder);
        path
    }

    #[test]
    fn an_imported_image_is_stored_under_its_content_digest() {
        let home = tempfile::tempdir().unwrap();
        let source_dir = tempfile::tempdir().unwrap();
        let source = write_png(source_dir.path(), "wallpaper.png", 64, 40);

        let file_name = import(&source, home.path()).unwrap();
        assert!(
            background_image_file_name_is_valid(&file_name),
            "{file_name} is not a content-addressed name"
        );
        let stored = path(home.path(), &file_name);
        assert!(stored.is_file());

        // Equal content reuses the file, and a replacement image at the same
        // source path gets its own name rather than invalidating the old one.
        assert_eq!(import(&source, home.path()).unwrap(), file_name);
        let replacement = write_png_in_color(
            source_dir.path(),
            "wallpaper-2.png",
            64,
            40,
            [200, 40, 10, 255],
        );
        std::fs::copy(&replacement, &source).unwrap();
        let next = import(&source, home.path()).unwrap();
        assert_ne!(next, file_name);
        assert!(path(home.path(), &next).is_file());
        assert!(
            stored.is_file(),
            "the replaced image stays until the user clears it"
        );
    }

    #[test]
    fn a_stored_image_must_be_resolvable_and_decodable_to_be_imported() {
        let home = tempfile::tempdir().unwrap();
        let source_dir = tempfile::tempdir().unwrap();

        let unsupported = source_dir.path().join("wallpaper.svg");
        std::fs::write(&unsupported, b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>").unwrap();
        let error = import(&unsupported, home.path()).unwrap_err();
        assert!(error.contains("PNG"), "unexpected rejection: {error}");

        let not_an_image = source_dir.path().join("wallpaper.png");
        std::fs::write(&not_an_image, b"not an image at all").unwrap();
        assert!(import(&not_an_image, home.path()).is_err());

        assert!(import(source_dir.path(), home.path()).is_err());

        let named_like_a_traversal = source_dir.path().join("wallpaper.jpg");
        std::fs::write(&named_like_a_traversal, b"still not an image").unwrap();
        assert!(import(&named_like_a_traversal, home.path()).is_err());
    }

    #[test]
    fn resolution_ignores_a_missing_home_name_or_file() {
        let home = tempfile::tempdir().unwrap();
        let source_dir = tempfile::tempdir().unwrap();
        let file_name = import(
            &write_png(source_dir.path(), "wallpaper.png", 32, 32),
            home.path(),
        )
        .unwrap();
        let stored = BackgroundImageUiState {
            file: Some(file_name.clone()),
            ..BackgroundImageUiState::default()
        };

        assert_eq!(
            resolve(Some(home.path()), &stored),
            Some(path(home.path(), &file_name))
        );
        assert_eq!(resolve(None, &stored), None);
        assert_eq!(
            resolve(
                Some(home.path()),
                &BackgroundImageUiState {
                    file: Some("../../etc/passwd.png".to_string()),
                    ..BackgroundImageUiState::default()
                }
            ),
            None
        );
        std::fs::remove_file(path(home.path(), &file_name)).unwrap();
        assert_eq!(resolve(Some(home.path()), &stored), None);
    }

    #[test]
    fn every_fit_maps_to_the_matching_object_fit() {
        assert!(matches!(
            object_fit(BackgroundImageFit::Cover),
            ObjectFit::Cover
        ));
        assert!(matches!(
            object_fit(BackgroundImageFit::Contain),
            ObjectFit::Contain
        ));
        assert!(matches!(
            object_fit(BackgroundImageFit::Fill),
            ObjectFit::Fill
        ));
    }

    /// A GIF or animated WebP is a wallpaper that loops, so it is accepted —
    /// and its frames are counted, because the renderer keeps every one of them
    /// in memory.
    #[test]
    fn an_animated_image_is_accepted_and_its_frames_are_counted() {
        let home = tempfile::tempdir().unwrap();
        let source_dir = tempfile::tempdir().unwrap();
        let source = write_animated_gif(source_dir.path(), "loop.gif", 64, 40, 6);

        assert_eq!(animation_frames(&source, image::ImageFormat::Gif), Some(6));
        let file_name = import(&source, home.path()).unwrap();
        assert!(background_image_file_name_is_valid(&file_name));
        assert!(file_name.ends_with(".gif"), "{file_name} lost its format");
        assert!(path(home.path(), &file_name).is_file());
    }

    /// Only a format that can animate reports frames; a still never pays for the
    /// budget, and an unreadable file is rejected later by the dimension check
    /// rather than by a false frame count.
    #[test]
    fn a_still_image_reports_no_frames_to_budget() {
        let source_dir = tempfile::tempdir().unwrap();
        let still = write_png(source_dir.path(), "still.png", 32, 32);
        assert_eq!(animation_frames(&still, image::ImageFormat::Png), None);
        assert_eq!(animation_frames(&still, image::ImageFormat::Bmp), None);

        let broken = source_dir.path().join("broken.gif");
        std::fs::write(&broken, b"not a gif").unwrap();
        assert_eq!(animation_frames(&broken, image::ImageFormat::Gif), None);
    }

    /// An animation is bounded by its whole decoded size, not by its canvas: a
    /// long or large loop is rejected before the file is copied, with a message
    /// that says what to do about it.
    #[test]
    fn an_animation_larger_than_the_budget_is_rejected() {
        let home = tempfile::tempdir().unwrap();
        let source_dir = tempfile::tempdir().unwrap();

        // 400x400 for 400 frames is 64 million pixels of frames, past the
        // 48-million budget, on a canvas that is far inside the still one.
        let heavy = write_animated_gif(source_dir.path(), "heavy.gif", 400, 400, 400);
        let error = import(&heavy, home.path()).unwrap_err();
        assert!(error.contains("720p"), "unexpected rejection: {error}");
        assert!(
            !home.path().join(BACKGROUND_IMAGE_DIRECTORY).exists(),
            "a rejected import stores nothing at all"
        );

        // The same canvas with a handful of frames is inside it.
        let light = write_animated_gif(source_dir.path(), "light.gif", 400, 400, 12);
        assert!(import(&light, home.path()).is_ok());
    }

    /// Images saved with a mismatched `.png` extension (commonly JPEGs or WebPs
    /// downloaded from the web) are detected by their magic bytes instead of
    /// failing with "Invalid PNG signature", and stored under their real format.
    #[test]
    fn a_mislabeled_png_imports_using_its_detected_format() {
        let home = tempfile::tempdir().unwrap();
        let source_dir = tempfile::tempdir().unwrap();

        let jpeg_as_png = source_dir.path().join("photo.png");
        image::RgbImage::from_pixel(64, 40, image::Rgb([12, 34, 56]))
            .save_with_format(&jpeg_as_png, image::ImageFormat::Jpeg)
            .unwrap();
        let jpeg_name = import(&jpeg_as_png, home.path()).unwrap();
        assert!(background_image_file_name_is_valid(&jpeg_name));
        assert!(
            jpeg_name.ends_with(".jpg"),
            "expected canonical .jpg extension, got {jpeg_name}"
        );
        assert!(path(home.path(), &jpeg_name).is_file());

        let webp_as_png = source_dir.path().join("artwork.png");
        image::RgbaImage::from_pixel(64, 40, image::Rgba([20, 40, 60, 255]))
            .save_with_format(&webp_as_png, image::ImageFormat::WebP)
            .unwrap();
        let webp_name = import(&webp_as_png, home.path()).unwrap();
        assert!(background_image_file_name_is_valid(&webp_name));
        assert!(
            webp_name.ends_with(".webp"),
            "expected canonical .webp extension, got {webp_name}"
        );
        assert!(path(home.path(), &webp_name).is_file());
    }

    /// An animation disguised with a `.png` extension still pays for the
    /// animation pixel budget and is stored under its real extension.
    #[test]
    fn a_mislabeled_animated_gif_still_enforces_the_animation_budget() {
        let home = tempfile::tempdir().unwrap();
        let source_dir = tempfile::tempdir().unwrap();

        let heavy = write_animated_gif(source_dir.path(), "heavy.png", 400, 400, 400);
        let error = import(&heavy, home.path()).unwrap_err();
        assert!(error.contains("720p"), "unexpected rejection: {error}");

        let light = write_animated_gif(source_dir.path(), "light.png", 64, 40, 6);
        let file_name = import(&light, home.path()).unwrap();
        assert!(background_image_file_name_is_valid(&file_name));
        assert!(
            file_name.ends_with(".gif"),
            "expected canonical .gif extension, got {file_name}"
        );
    }

    /// A file carrying a PNG signature but truncated or corrupted payload is
    /// still rejected as an invalid image, and every accepted canonical
    /// extension stays registered in `BACKGROUND_IMAGE_EXTENSIONS`.
    #[test]
    fn corrupt_headers_are_rejected_and_canonical_extensions_are_valid() {
        use vibex_desktop_model::BACKGROUND_IMAGE_EXTENSIONS;

        let home = tempfile::tempdir().unwrap();
        let source_dir = tempfile::tempdir().unwrap();

        let corrupt_png = source_dir.path().join("corrupt.png");
        std::fs::write(&corrupt_png, b"\x89PNG\r\n\x1a\nnot-a-valid-ihdr").unwrap();
        let error = import(&corrupt_png, home.path()).unwrap_err();
        assert!(
            error.contains("unsupported or invalid image"),
            "unexpected rejection: {error}"
        );

        for format in [
            image::ImageFormat::Png,
            image::ImageFormat::Jpeg,
            image::ImageFormat::WebP,
            image::ImageFormat::Gif,
            image::ImageFormat::Bmp,
            image::ImageFormat::Tiff,
        ] {
            let ext = canonical_extension(format).expect("supported format must map to extension");
            assert!(
                BACKGROUND_IMAGE_EXTENSIONS.contains(&ext),
                "{ext} must be accepted by BACKGROUND_IMAGE_EXTENSIONS"
            );
        }
        assert_eq!(canonical_extension(image::ImageFormat::Ico), None);
        assert_eq!(canonical_extension(image::ImageFormat::Avif), None);
    }

    /// Writes a minimal valid PNG IHDR + empty IDAT header declaring
    /// `width × height` without allocating or encoding pixel data, for
    /// header-guard tests.
    fn write_png_header_only(directory: &Path, name: &str, width: u32, height: u32) -> PathBuf {
        fn push_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
            let mut crc: u32 = 0xFFFF_FFFF;
            for &byte in kind.iter().chain(data.iter()) {
                crc ^= u32::from(byte);
                for _ in 0..8 {
                    crc = if crc & 1 != 0 {
                        (crc >> 1) ^ 0xEDB8_8320
                    } else {
                        crc >> 1
                    };
                }
            }
            crc ^= 0xFFFF_FFFF;
            out.extend_from_slice(&(data.len() as u32).to_be_bytes());
            out.extend_from_slice(kind);
            out.extend_from_slice(data);
            out.extend_from_slice(&crc.to_be_bytes());
        }

        let mut ihdr = Vec::with_capacity(13);
        ihdr.extend_from_slice(&width.to_be_bytes());
        ihdr.extend_from_slice(&height.to_be_bytes());
        ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);

        let mut bytes = Vec::with_capacity(45);
        bytes.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        push_chunk(&mut bytes, b"IHDR", &ihdr);
        push_chunk(&mut bytes, b"IDAT", &[]);

        let path = directory.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    /// Static images wider/taller than the GPU-safe edge limit (8192 px) are
    /// automatically downscaled to fit within 5120 px rather than rejected,
    /// encoding opaque images as JPEG and preserving PNG alpha when present.
    #[test]
    fn an_oversized_static_image_is_downscaled_instead_of_rejected() {
        let home = tempfile::tempdir().unwrap();
        let source_dir = tempfile::tempdir().unwrap();

        let opaque_wide = write_png(source_dir.path(), "wide-opaque.png", 9000, 16);
        let opaque_name = import(&opaque_wide, home.path()).unwrap();
        assert!(background_image_file_name_is_valid(&opaque_name));
        assert!(
            opaque_name.ends_with(".jpg"),
            "opaque downscaled image should be stored as .jpg, got {opaque_name}"
        );
        let stored_opaque = path(home.path(), &opaque_name);
        let (w, h) = image::image_dimensions(&stored_opaque).unwrap();
        assert_eq!(w, BACKGROUND_IMAGE_DOWNSCALE_MAX_EDGE);
        assert!(h > 0 && h <= 16);
        // Re-importing the same oversized image produces the same digest/file.
        assert_eq!(import(&opaque_wide, home.path()).unwrap(), opaque_name);

        let transparent_wide = write_png_in_color(
            source_dir.path(),
            "wide-alpha.png",
            9000,
            16,
            [10, 20, 30, 128],
        );
        let transparent_name = import(&transparent_wide, home.path()).unwrap();
        assert!(background_image_file_name_is_valid(&transparent_name));
        assert!(
            transparent_name.ends_with(".png"),
            "transparent downscaled image should preserve .png, got {transparent_name}"
        );
        let stored_transparent = path(home.path(), &transparent_name);
        let (tw, th) = image::image_dimensions(&stored_transparent).unwrap();
        assert_eq!(tw, BACKGROUND_IMAGE_DOWNSCALE_MAX_EDGE);
        assert!(th > 0 && th <= 16);
    }

    /// Static images whose total pixel count exceeds the direct-store ceiling
    /// (even when both edges are inside the GPU edge limit) are also downscaled
    /// cleanly instead of failing with "dimensions are too large".
    #[test]
    fn a_static_image_over_the_stored_pixel_budget_is_downscaled() {
        let home = tempfile::tempdir().unwrap();
        let source_dir = tempfile::tempdir().unwrap();

        let source = write_png(source_dir.path(), "dense.png", 400, 300);
        // 400×300 = 120,000 pixels > 100,000 max_stored_pixels, while edges <= 8192.
        let file_name =
            import_with_limits(&source, home.path(), 100_000, 8192, 200, 1_000_000).unwrap();
        assert!(background_image_file_name_is_valid(&file_name));
        assert!(file_name.ends_with(".jpg"));
        let (w, h) = image::image_dimensions(path(home.path(), &file_name)).unwrap();
        assert_eq!((w, h), (200, 150));
    }

    /// Extreme decompression-bomb headers past the 250 MP decode ceiling are
    /// rejected immediately from the image header without allocating.
    #[test]
    fn an_extreme_canvas_past_the_decode_guard_is_still_rejected() {
        let home = tempfile::tempdir().unwrap();
        let source_dir = tempfile::tempdir().unwrap();

        let bomb = write_png_header_only(source_dir.path(), "bomb.png", 20_000, 20_000);
        let error = import(&bomb, home.path()).unwrap_err();
        assert!(
            error.contains("dimensions are too large"),
            "unexpected rejection: {error}"
        );
        assert!(!home.path().join(BACKGROUND_IMAGE_DIRECTORY).exists());
    }

    /// An animated wallpaper loops only if its image element declares an id: the
    /// frame cursor lives in that element's state, and gpui's animated path is
    /// gated on the element having one at all.
    ///
    /// The loop itself cannot be observed here — gpui advances frames only while
    /// the window reports itself active, and the test platform's windows report
    /// themselves inactive — so this asserts the property the framework asks
    /// for, through the same `Element::id`.
    #[test]
    fn the_wallpaper_image_declares_the_id_an_animation_loops_under() {
        let state = BackgroundImageUiState::default();
        let image = wallpaper_image(&state, Path::new("/nonexistent/wallpaper.gif"));

        // Qualified: `InteractiveElement::id` is the builder that *sets* one.
        match gpui::Element::id(&image) {
            Some(gpui::ElementId::Name(name)) => {
                assert_eq!(name.as_ref(), WALLPAPER_IMAGE_ELEMENT_ID)
            }
            other => panic!(
                "an animated wallpaper needs a named element id to keep its frame cursor, got \
                 {other:?}"
            ),
        }
    }

    #[test]
    fn static_wallpaper_blur_generates_caches_and_softens_hard_edges() {
        let home = tempfile::tempdir().unwrap();
        let source_dir = tempfile::tempdir().unwrap();
        let source_path = source_dir.path().join("split.png");

        // Half black, half white: blurring must produce intermediate greys
        // across the seam.
        let mut canvas = image::RgbaImage::new(64, 32);
        for (x, _, pixel) in canvas.enumerate_pixels_mut() {
            *pixel = if x < 32 {
                image::Rgba([0, 0, 0, 255])
            } else {
                image::Rgba([255, 255, 255, 255])
            };
        }
        canvas.save(&source_path).unwrap();

        let file_name = import(&source_path, home.path()).unwrap();
        assert_eq!(
            resolve_blurred_cached(home.path(), &file_name, 45, true),
            None
        );
        assert!(claim_blur_generation(home.path(), &file_name, 45, true));
        assert!(
            !claim_blur_generation(home.path(), &file_name, 45, true),
            "duplicate concurrent claims for the same blur key must coalesce"
        );

        let blurred_path = generate_blurred(home.path(), &file_name, 45, true)
            .expect("static wallpaper should blur");
        assert!(blurred_path.is_file());
        assert_eq!(
            resolve_blurred_cached(home.path(), &file_name, 45, true),
            Some(blurred_path.clone())
        );

        let blurred = image::open(&blurred_path).unwrap().to_rgb8();
        let seam = blurred.get_pixel(32, 16)[0];
        assert!(
            (40..=215).contains(&seam),
            "Gaussian blur must soften the hard edge across x=32, got luminance {seam}"
        );

        // Light-mode glass proxy lifts pure-black shadows gently while keeping
        // a distinct cache entry from dark mode.
        let light_blurred_path = generate_blurred(home.path(), &file_name, 45, false)
            .expect("light-mode glass proxy should blur");
        assert_ne!(light_blurred_path, blurred_path);
        let light_blurred = image::open(&light_blurred_path).unwrap().to_rgb8();
        let dark_shadow = blurred.get_pixel(0, 16)[0];
        let light_shadow = light_blurred.get_pixel(0, 16)[0];
        assert!(
            light_shadow >= 28 && light_shadow > dark_shadow + 20,
            "light glass proxy must lift pure-black shadow ({dark_shadow} -> {light_shadow})"
        );
    }

    #[test]
    fn glass_backdrop_enhancement_boosts_chroma_without_crushing_highlights() {
        let mut src = image::RgbImage::new(4, 4);
        for pixel in src.pixels_mut() {
            *pixel = image::Rgb([70, 130, 190]);
        }
        let enhanced_dark =
            enhance_glass_backdrop(image::DynamicImage::ImageRgb8(src.clone()), true).to_rgb8();
        let p = enhanced_dark.get_pixel(0, 0);
        let orig_spread = 190_i32 - 70_i32;
        let new_spread = i32::from(p[2]) - i32::from(p[0]);
        assert!(
            new_spread > orig_spread,
            "chroma spread should increase for glass vibrancy ({orig_spread} -> {new_spread})"
        );
    }

    #[test]
    fn sidebar_frosted_blur_floor_and_sigma_scale_monotonically() {
        assert_eq!(blur_sigma(0), 0.0);
        assert!(blur_sigma(45) > 0.0);
        assert!(blur_sigma(100) > blur_sigma(45));
        assert_eq!(blur_sigma(200), blur_sigma(100));

        let sharp = BackgroundImageUiState {
            blur_percent: 0,
            ..Default::default()
        };
        assert_eq!(effective_sidebar_blur_percent(&sharp, false), 0);
        assert_eq!(
            effective_sidebar_blur_percent(&sharp, true),
            SIDEBAR_FROSTED_WALLPAPER_BLUR_PERCENT
        );

        let stronger = BackgroundImageUiState {
            blur_percent: 80,
            ..Default::default()
        };
        assert_eq!(effective_sidebar_blur_percent(&stronger, true), 80);
    }

    #[test]
    fn blur_cache_bounds_settled_entries_preserves_pending_and_recovers_poison() {
        let mut cache = BlurCache::default();
        let home = PathBuf::from("/virtual/home");

        let pending_keys: Vec<BlurCacheKey> = (1..=3)
            .map(|idx| BlurCacheKey {
                home: home.clone(),
                file_name: format!("pending-{idx}.png"),
                blur_percent: 45,
                is_dark: true,
            })
            .collect();
        for key in &pending_keys {
            assert!(cache.insert_pending(key.clone()));
            assert!(!cache.insert_pending(key.clone()));
        }

        let extra = 40usize;
        let total_settled = MAX_BLUR_CACHE_ENTRIES + extra;
        for idx in 0..total_settled {
            let key = BlurCacheKey {
                home: home.clone(),
                file_name: format!("settled-{idx}.png"),
                blur_percent: ((idx % 100) + 1) as u16,
                is_dark: idx % 2 == 0,
            };
            let entry = if idx % 3 == 0 {
                BlurCacheEntry::Unsupported
            } else {
                BlurCacheEntry::Ready(home.join(format!("blur-{idx}.jpg")))
            };
            cache.insert_settled(key, entry);
        }

        assert_eq!(cache.settled_count(), MAX_BLUR_CACHE_ENTRIES);
        assert_eq!(
            cache.entries.len(),
            MAX_BLUR_CACHE_ENTRIES + pending_keys.len()
        );
        for key in &pending_keys {
            assert!(
                matches!(cache.entries.get(key), Some(BlurCacheEntry::Pending)),
                "in-flight Pending entry must never be evicted"
            );
        }
        // Oldest settled entries were evicted FIFO while newest remain.
        assert!(!cache.entries.contains_key(&BlurCacheKey {
            home: home.clone(),
            file_name: "settled-0.png".to_string(),
            blur_percent: 1,
            is_dark: true,
        }));
        assert!(cache.entries.contains_key(&BlurCacheKey {
            home: home.clone(),
            file_name: format!("settled-{}.png", total_settled - 1),
            blur_percent: (((total_settled - 1) % 100) + 1) as u16,
            is_dark: (total_settled - 1).is_multiple_of(2),
        }));

        // Settling an in-flight Pending entry keeps settled count bounded at MAX_BLUR_CACHE_ENTRIES.
        cache.insert_settled(
            pending_keys[0].clone(),
            BlurCacheEntry::Ready(home.join("pending-1-done.jpg")),
        );
        assert_eq!(cache.settled_count(), MAX_BLUR_CACHE_ENTRIES);
        assert!(matches!(
            cache.entries.get(&pending_keys[0]),
            Some(BlurCacheEntry::Ready(_))
        ));
        assert!(matches!(
            cache.entries.get(&pending_keys[1]),
            Some(BlurCacheEntry::Pending)
        ));

        // Poisoned mutex recovery must yield the inner BlurCache without panicking.
        let shared = std::sync::Arc::new(Mutex::new(cache));
        let shared_for_panic = std::sync::Arc::clone(&shared);
        let _ = std::thread::spawn(move || {
            let _guard = shared_for_panic.lock().unwrap();
            panic!("simulated worker panic holding blur cache lock");
        })
        .join();
        assert!(shared.lock().is_err(), "mutex should be poisoned");
        let recovered = lock_mutex_recover(&shared);
        assert_eq!(recovered.settled_count(), MAX_BLUR_CACHE_ENTRIES);
    }

    #[test]
    fn background_and_blur_installers_repair_zero_byte_files_without_temp_leaks() {
        let home = tempfile::tempdir().unwrap();
        let source_dir = tempfile::tempdir().unwrap();
        let source = write_png(source_dir.path(), "wallpaper.png", 64, 40);
        let digest = file_digest(&source).unwrap();

        // 1. Seed a 0-byte leftover destination for `install_copy` (`import`).
        let bg_dir = home.path().join(BACKGROUND_IMAGE_DIRECTORY);
        std::fs::create_dir_all(&bg_dir).unwrap();
        let copy_dest = bg_dir.join(format!("{digest}.png"));
        std::fs::write(&copy_dest, b"").unwrap();
        assert_eq!(std::fs::metadata(&copy_dest).unwrap().len(), 0);
        assert_eq!(
            resolve(
                Some(home.path()),
                &BackgroundImageUiState {
                    file: Some(format!("{digest}.png")),
                    ..Default::default()
                }
            ),
            None,
            "0-byte wallpaper must not resolve as a valid background image"
        );

        let imported = import(&source, home.path()).unwrap();
        assert_eq!(imported, format!("{digest}.png"));
        assert_eq!(
            std::fs::read(&copy_dest).unwrap(),
            std::fs::read(&source).unwrap()
        );

        // 2. Seed a 0-byte leftover destination for `install_bytes`.
        let raw_bytes = b"synthetic-encoded-image-payload";
        let bytes_digest = format!("{:x}", Sha256::digest(raw_bytes));
        let bytes_dest = bg_dir.join(format!("{bytes_digest}.jpg"));
        std::fs::write(&bytes_dest, b"").unwrap();
        let installed = install_bytes(home.path(), &bytes_digest, "jpg", raw_bytes).unwrap();
        assert_eq!(installed, format!("{bytes_digest}.jpg"));
        assert_eq!(std::fs::read(&bytes_dest).unwrap(), raw_bytes);

        // Verify zero leftover `.tmp` files in `backgrounds/`.
        for entry in std::fs::read_dir(&bg_dir).unwrap() {
            let name = entry.unwrap().file_name().to_string_lossy().into_owned();
            assert!(
                !name.contains(".tmp"),
                "unexpected leftover temp file in backgrounds/: {name}"
            );
        }

        // 3. Seed a 0-byte leftover blurred proxy and verify `resolve_blurred_cached`
        // ignores it and `generate_blurred` repairs it without leaving `.tmp` files.
        let blur_dir = bg_dir.join(BACKGROUND_IMAGE_BLUR_SUBDIRECTORY);
        std::fs::create_dir_all(&blur_dir).unwrap();
        let zero_blur = blur_dir.join(format!("{digest}-b45-d-{GLASS_BLUR_CACHE_VERSION}.jpg"));
        std::fs::write(&zero_blur, b"").unwrap();
        assert_eq!(
            resolve_blurred_cached(home.path(), &imported, 45, true),
            None
        );

        let blurred_path = generate_blurred(home.path(), &imported, 45, true)
            .expect("blur generation repairs 0-byte");
        assert!(is_non_empty_file(&blurred_path));
        for entry in std::fs::read_dir(&blur_dir).unwrap() {
            let name = entry.unwrap().file_name().to_string_lossy().into_owned();
            assert!(
                !name.contains(".tmp"),
                "unexpected leftover temp file in backgrounds/blur/: {name}"
            );
        }
    }

    #[test]
    fn install_copy_from_reader_bounds_growth_hashes_identically_and_cleans_temps() {
        let home = tempfile::tempdir().unwrap();
        let source_dir = tempfile::tempdir().unwrap();
        let source = write_png(source_dir.path(), "wallpaper.png", 64, 40);
        let raw_bytes = std::fs::read(&source).unwrap();
        let expected_digest = file_digest(&source).unwrap();

        // In-bounds streaming copy produces byte-identical content-addressed output.
        let mut cursor = std::io::Cursor::new(raw_bytes.clone());
        let file_name =
            install_copy_from_reader(home.path(), "png", &mut cursor, raw_bytes.len() as u64)
                .expect("exact-size stream copy should succeed");
        assert_eq!(file_name, format!("{expected_digest}.png"));
        assert_eq!(
            std::fs::read(path(home.path(), &file_name)).unwrap(),
            raw_bytes
        );

        // Re-importing identical content cleans up its sibling temp file.
        let mut second_cursor = std::io::Cursor::new(raw_bytes.clone());
        let reimported = install_copy_from_reader(
            home.path(),
            "png",
            &mut second_cursor,
            raw_bytes.len() as u64,
        )
        .expect("re-import of identical bytes should succeed");
        assert_eq!(reimported, file_name);

        // A stream that grows past max_source_bytes mid-read is rejected and leaves zero .tmp files.
        let oversized = vec![0xABu8; 4096];
        let mut oversized_cursor = std::io::Cursor::new(oversized);
        let err = install_copy_from_reader(home.path(), "png", &mut oversized_cursor, 1024)
            .expect_err("oversized stream must fail");
        assert_eq!(err, "the selected image is larger than 32 MB");

        let bg_dir = home.path().join(BACKGROUND_IMAGE_DIRECTORY);
        for entry in std::fs::read_dir(&bg_dir).unwrap() {
            let name = entry.unwrap().file_name().to_string_lossy().into_owned();
            assert!(
                !name.contains(".tmp"),
                "unexpected leftover temp file in backgrounds/: {name}"
            );
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn import_rejects_fifo_without_blocking() {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt as _;

        let home = tempfile::tempdir().unwrap();
        let source_dir = tempfile::tempdir().unwrap();
        let fifo_path = source_dir.path().join("wallpaper.png");
        let c_fifo = CString::new(fifo_path.as_os_str().as_bytes()).expect("fifo CString");
        let rc = unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) };
        assert_eq!(rc, 0, "mkfifo should succeed");

        let err = import(&fifo_path, home.path()).expect_err("FIFO must be rejected");
        assert_eq!(err, "the selected path is not a file");
        assert!(!home.path().join(BACKGROUND_IMAGE_DIRECTORY).exists());
    }
}
