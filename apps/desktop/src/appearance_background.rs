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

use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, InteractiveElement as _, IntoElement, ObjectFit, ParentElement as _, Styled as _,
    StyledImage as _, div, img, px,
};
use sha2::{Digest, Sha256};
use vibex_desktop_model::{
    BackgroundImageFit, BackgroundImageUiState, background_image_file_name_is_valid,
};

use crate::{locale, theme};

/// Directory under the runtime home that holds imported background images.
pub(crate) const BACKGROUND_IMAGE_DIRECTORY: &str = "backgrounds";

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

/// The preview size the appearance page paints a stored image at.
pub(crate) const BACKGROUND_IMAGE_THUMBNAIL_SIZE: f32 = 36.0;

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
    path.is_file().then_some(path)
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

fn import_with_limits(
    source: &Path,
    home: &Path,
    max_stored_pixels: u64,
    max_stored_edge: u32,
    downscale_max_edge: u32,
    max_decode_pixels: u64,
) -> Result<String, String> {
    let metadata = std::fs::metadata(source)
        .map_err(|error| format!("could not read the selected file: {error}"))?;
    if !metadata.is_file() {
        return Err("the selected path is not a file".to_string());
    }
    if metadata.len() > BACKGROUND_IMAGE_MAX_SOURCE_BYTES {
        return Err("the selected image is larger than 32 MB".to_string());
    }
    let file = std::fs::File::open(source)
        .map_err(|error| format!("could not read the selected file: {error}"))?;
    let mut reader = image::ImageReader::new(std::io::BufReader::new(file))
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

    let animated_frames = animation_frames(source, format);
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
        let (encoded, stored_extension) = decode_and_downscale(source, format, downscale_max_edge)?;
        let digest = format!("{:x}", Sha256::digest(&encoded));
        return install_bytes(home, &digest, stored_extension, &encoded);
    }

    let digest = file_digest(source)?;
    install_copy(home, &digest, extension, source)
}

fn decode_limits() -> image::Limits {
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(BACKGROUND_IMAGE_MAX_DECODE_ALLOC_BYTES);
    limits
}

fn install_copy(
    home: &Path,
    digest: &str,
    extension: &str,
    source: &Path,
) -> Result<String, String> {
    let file_name = format!("{digest}.{extension}");
    let directory = home.join(BACKGROUND_IMAGE_DIRECTORY);
    std::fs::create_dir_all(&directory)
        .map_err(|error| format!("could not create background image storage: {error}"))?;
    let destination = directory.join(&file_name);
    if !destination.exists() {
        let temporary = directory.join(format!(".{digest}.tmp"));
        if let Err(error) = std::fs::copy(source, &temporary) {
            let _ = std::fs::remove_file(&temporary);
            return Err(format!("could not store the background image: {error}"));
        }
        if let Err(error) = std::fs::rename(&temporary, &destination) {
            let _ = std::fs::remove_file(&temporary);
            return Err(format!("could not install the background image: {error}"));
        }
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
    if !destination.exists() {
        let temporary = directory.join(format!(".{digest}.tmp"));
        if let Err(error) = std::fs::write(&temporary, bytes) {
            let _ = std::fs::remove_file(&temporary);
            return Err(format!("could not store the background image: {error}"));
        }
        if let Err(error) = std::fs::rename(&temporary, &destination) {
            let _ = std::fs::remove_file(&temporary);
            return Err(format!("could not install the background image: {error}"));
        }
    }
    Ok(file_name)
}

fn decode_and_downscale(
    source: &Path,
    format: image::ImageFormat,
    max_edge: u32,
) -> Result<(Vec<u8>, &'static str), String> {
    use image::ImageDecoder as _;

    let file = std::fs::File::open(source)
        .map_err(|error| format!("could not read the selected file: {error}"))?;
    let mut reader = image::ImageReader::with_format(std::io::BufReader::new(file), format);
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
fn animation_frames(source: &Path, format: image::ImageFormat) -> Option<u32> {
    use image::AnimationDecoder as _;

    let reader = std::io::BufReader::new(std::fs::File::open(source).ok()?);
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

/// The SHA-256 of a file's bytes, read in chunks so a large wallpaper never has
/// to be held in memory to be named.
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

/// A small preview of the stored image for the appearance page.
pub(crate) fn thumbnail(path: &Path) -> AnyElement {
    img(path.to_path_buf())
        .w(px(BACKGROUND_IMAGE_THUMBNAIL_SIZE))
        .h(px(BACKGROUND_IMAGE_THUMBNAIL_SIZE))
        .flex_none()
        .rounded(px(6.0))
        .overflow_hidden()
        .object_fit(ObjectFit::Cover)
        .into_any_element()
}

/// The labels the appearance page paints for the wallpaper controls.
///
/// They live here rather than at the call site because the settings search
/// finds a row by its own title: the page and the search index read the same
/// string, so a row can never be listed under a title it does not carry.
pub(crate) fn setting_title() -> &'static str {
    locale::text("Background image", "背景图片", "背景圖片")
}

pub(crate) fn setting_description() -> &'static str {
    locale::text(
        "Paint an image of your own behind the workbench. The theme's panels turn translucent so it shows through, and the veil below keeps the text on them readable. A GIF or animated WebP loops while the window is active, and holds still under reduced motion.",
        "在工作台后面铺一张自己的图片。主题面板会变为半透明以透出图片，下方暗化用于保证文字可读。GIF 或动态 WebP 会在窗口激活时循环播放，开启减少动效时保持静止。",
        "在工作台後面鋪一張自己的圖片。主題面板會變為半透明以透出圖片，下方暗化用於保證文字可讀。GIF 或動態 WebP 會在視窗啟用時循環播放，開啟減少動效時保持靜止。",
    )
}

/// The localized name of a fit, for the settings control.
pub(crate) fn fit_label(fit: BackgroundImageFit) -> &'static str {
    match fit {
        BackgroundImageFit::Cover => locale::text("Fill the window", "铺满窗口", "鋪滿視窗"),
        BackgroundImageFit::Contain => locale::text("Show it all", "完整显示", "完整顯示"),
        BackgroundImageFit::Fill => locale::text("Stretch to fit", "拉伸填充", "拉伸填充"),
    }
}

/// The row that offers the three fits, described as the set of choices rather
/// than as the one selected, because that is what the row is for.
pub(crate) fn fit_title() -> &'static str {
    locale::text("Fit", "填充方式", "填充方式")
}

pub(crate) fn fit_setting_description() -> &'static str {
    locale::text(
        "Fill the window and crop whatever overflows, show the whole image inside it, or stretch it to the window's shape.",
        "铺满窗口并裁掉超出部分、完整显示整张图片，或将图片拉伸到窗口比例。",
        "鋪滿視窗並裁掉超出部分、完整顯示整張圖片，或將圖片拉伸到視窗比例。",
    )
}

pub(crate) fn veil_title() -> &'static str {
    locale::text("Image veil", "图片暗化", "圖片暗化")
}

pub(crate) fn veil_description() -> &'static str {
    locale::text(
        "How much of the theme's page color is laid over the image. Raise it when text is hard to read on a bright picture.",
        "主题底色覆盖在图片上的比例。图片较亮、文字不易阅读时调高。",
        "主題底色覆蓋在圖片上的比例。圖片較亮、文字不易閱讀時調高。",
    )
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
}
