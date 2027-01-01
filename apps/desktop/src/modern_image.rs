//! Zero-C-link-dependency decoder for modern image formats (`.avif`, `.heic`, `.heif`).
//!
//! Platform strategy (per `docs/specs/runtime/universal-file-workbench.md`):
//! - **macOS**: system `ImageIO` (`CGImageSourceCreateWithData`) + `CoreGraphics` bitmap decode.
//! - **Linux**: runtime dynamic probe for `libheif.so.1` via `libloading` (zero build-time C/FFI
//!   dependency; handles both HEIC/HEIF and AVIF when the host has `libheif` plugins installed).
//! - **Windows**: Windows Imaging Component (`IWICImagingFactory` / WIC), using system HEIF/AV1
//!   extensions when present.
//!
//! Whenever the host lacks a runtime codec, decoding returns a typed
//! `BackendError::unsupported("image_codec_unavailable", ...)` so the workbench renders a calm
//! diagnostic card with an **Open in system app** escape hatch instead of a broken image.

use std::path::Path;
use std::sync::Arc;

use gpui::RenderImage;
use image::{Frame, RgbaImage};
use vibex_backend::BackendError;
use vibex_desktop_model::{IMAGE_MAX_DECODED_BYTES, IMAGE_MAX_DIMENSION};

/// Returns `true` when `path` has a modern container image extension handled by this module.
pub(crate) fn is_modern_image_path(path: &str) -> bool {
    matches!(
        Path::new(path)
            .extension()
            .and_then(|ext| ext.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some("avif" | "heic" | "heif")
    )
}

/// Decodes a modern `.avif`, `.heic`, or `.heif` byte payload into straight-alpha RGBA8 pixels
/// bounded by [`IMAGE_MAX_DIMENSION`] and [`IMAGE_MAX_DECODED_BYTES`].
pub(crate) fn decode_modern_image_rgba(
    path: &str,
    bytes: &[u8],
) -> Result<RgbaImage, BackendError> {
    if bytes.is_empty() {
        return Err(BackendError::failed(
            "image_decode_failed",
            "Image file is empty",
        ));
    }
    let format_label = Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_uppercase)
        .unwrap_or_else(|| "IMAGE".to_string());

    #[cfg(target_os = "macos")]
    {
        decode_macos_imageio(bytes, &format_label)
    }
    #[cfg(target_os = "linux")]
    {
        decode_linux_libheif(bytes, &format_label)
    }
    #[cfg(target_os = "windows")]
    {
        decode_windows_wic(bytes, &format_label)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        Err(codec_unavailable_error(
            &format_label,
            "No native decoder is configured for this platform",
        ))
    }
}

/// Converts straight-alpha RGBA8 pixels into a GPUI [`RenderImage`] (BGRA8).
pub(crate) fn rgba_to_render_image(mut rgba: RgbaImage) -> Arc<RenderImage> {
    for pixel in rgba.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Arc::new(RenderImage::new(vec![Frame::new(rgba)]))
}

fn validate_dimensions(width: u32, height: u32) -> Result<usize, BackendError> {
    if width == 0 || height == 0 || width > IMAGE_MAX_DIMENSION || height > IMAGE_MAX_DIMENSION {
        return Err(BackendError::failed(
            "image_budget_exceeded",
            format!("Image dimensions {width}x{height} exceed preview bounds"),
        ));
    }
    let byte_len = (width as usize)
        .checked_mul(height as usize)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| {
            BackendError::failed("image_budget_exceeded", "Image pixel buffer overflow")
        })?;
    if byte_len > IMAGE_MAX_DECODED_BYTES {
        return Err(BackendError::failed(
            "image_budget_exceeded",
            format!("Decoded image ({byte_len} bytes) exceeds preview budget"),
        ));
    }
    Ok(byte_len)
}

fn codec_unavailable_error(format_label: &str, detail: &str) -> BackendError {
    BackendError::unsupported(
        "image_codec_unavailable",
        format!(
            "{format_label} preview requires a system codec ({detail}). Use Open in system app to view this file."
        ),
    )
}

#[cfg(target_os = "macos")]
fn decode_macos_imageio(bytes: &[u8], format_label: &str) -> Result<RgbaImage, BackendError> {
    use core::ffi::c_void;
    use objc2_core_foundation::{CFData, CGPoint, CGRect, CGSize};
    use objc2_core_graphics::{
        CGBitmapContextCreate, CGColorSpace, CGContext, CGImage, CGImageAlphaInfo,
    };
    use objc2_image_io::CGImageSource;

    let cf_data = CFData::from_bytes(bytes);
    let source = unsafe { CGImageSource::with_data(&cf_data, None) }.ok_or_else(|| {
        codec_unavailable_error(format_label, "macOS ImageIO could not open image source")
    })?;
    let cg_image = unsafe { source.image_at_index(0, None) }.ok_or_else(|| {
        codec_unavailable_error(format_label, "macOS ImageIO could not decode image frame")
    })?;

    let width = u32::try_from(CGImage::width(Some(&cg_image))).unwrap_or(0);
    let height = u32::try_from(CGImage::height(Some(&cg_image))).unwrap_or(0);
    let byte_len = validate_dimensions(width, height)?;
    let mut pixels = vec![0u8; byte_len];
    let bytes_per_row = (width as usize) * 4;
    let color_space = CGColorSpace::new_device_rgb().ok_or_else(|| {
        BackendError::failed("image_decode_failed", "Failed to create RGB color space")
    })?;
    let bitmap_info = CGImageAlphaInfo::PremultipliedLast.0;
    let ctx = unsafe {
        CGBitmapContextCreate(
            pixels.as_mut_ptr().cast::<c_void>(),
            width as usize,
            height as usize,
            8,
            bytes_per_row,
            Some(&color_space),
            bitmap_info,
        )
    }
    .ok_or_else(|| {
        BackendError::failed("image_decode_failed", "Failed to create bitmap context")
    })?;

    let rect = CGRect {
        origin: CGPoint { x: 0.0, y: 0.0 },
        size: CGSize {
            width: f64::from(width),
            height: f64::from(height),
        },
    };
    CGContext::draw_image(Some(&ctx), rect, Some(&cg_image));

    // Unpremultiply RGBA8888 to straight alpha.
    for px in pixels.chunks_exact_mut(4) {
        let a = px[3];
        if a > 0 && a < 255 {
            let alpha = f32::from(a) / 255.0;
            px[0] = (f32::from(px[0]) / alpha).min(255.0) as u8;
            px[1] = (f32::from(px[1]) / alpha).min(255.0) as u8;
            px[2] = (f32::from(px[2]) / alpha).min(255.0) as u8;
        }
    }

    RgbaImage::from_raw(width, height, pixels).ok_or_else(|| {
        BackendError::failed(
            "image_decode_failed",
            "Decoded pixel buffer size did not match image dimensions",
        )
    })
}

#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
fn decode_linux_libheif(bytes: &[u8], format_label: &str) -> Result<RgbaImage, BackendError> {
    use std::ffi::{CStr, c_char, c_int, c_void};

    #[repr(C)]
    struct HeifError {
        code: u32,
        subcode: u32,
        message: *const c_char,
    }

    impl HeifError {
        fn message_str(&self) -> String {
            if self.message.is_null() {
                format!("code={} subcode={}", self.code, self.subcode)
            } else {
                unsafe { CStr::from_ptr(self.message) }
                    .to_string_lossy()
                    .into_owned()
            }
        }
    }

    // Standard `libheif` C enum constants (stable ABI since libheif 1.0).
    const HEIF_COLORSPACE_RGB: u32 = 1;
    const HEIF_CHROMA_INTERLEAVED_RGBA: u32 = 11;
    const HEIF_CHANNEL_INTERLEAVED: u32 = 10;
    const HEIF_ERROR_UNSUPPORTED_FEATURE: u32 = 4;
    const HEIF_ERROR_UNSUPPORTED_FILETYPE: u32 = 3;
    const HEIF_ERROR_DECODER_PLUGIN_ERROR: u32 = 11;

    type ContextAllocFn = unsafe extern "C" fn() -> *mut c_void;
    type ContextFreeFn = unsafe extern "C" fn(*mut c_void);
    type ReadFromMemoryFn =
        unsafe extern "C" fn(*mut c_void, *const c_void, usize, *const c_void) -> HeifError;
    type GetPrimaryHandleFn = unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> HeifError;
    type HandleReleaseFn = unsafe extern "C" fn(*const c_void);
    type HandleGetDimFn = unsafe extern "C" fn(*const c_void) -> c_int;
    type DecodeImageFn =
        unsafe extern "C" fn(*const c_void, *mut *mut c_void, u32, u32, *const c_void) -> HeifError;
    type ImageGetPlaneReadonlyFn =
        unsafe extern "C" fn(*const c_void, u32, *mut c_int) -> *const u8;
    type ImageGetDimFn = unsafe extern "C" fn(*const c_void, u32) -> c_int;
    type ImageReleaseFn = unsafe extern "C" fn(*const c_void);

    let library = ["libheif.so.1", "libheif.so"]
        .into_iter()
        .find_map(|name| unsafe { libloading::Library::new(name).ok() })
        .ok_or_else(|| {
            codec_unavailable_error(format_label, "libheif.so.1 is not installed on this host")
        })?;

    unsafe {
        let ctx_alloc: libloading::Symbol<'_, ContextAllocFn> = library
            .get(b"heif_context_alloc\0")
            .map_err(|e| codec_unavailable_error(format_label, &e.to_string()))?;
        let ctx_free: libloading::Symbol<'_, ContextFreeFn> =
            library
                .get(b"heif_context_free\0")
                .map_err(|e| codec_unavailable_error(format_label, &e.to_string()))?;
        let read_mem: libloading::Symbol<'_, ReadFromMemoryFn> = library
            .get(b"heif_context_read_from_memory_without_copy\0")
            .map_err(|e| codec_unavailable_error(format_label, &e.to_string()))?;
        let get_primary: libloading::Symbol<'_, GetPrimaryHandleFn> = library
            .get(b"heif_context_get_primary_image_handle\0")
            .map_err(|e| codec_unavailable_error(format_label, &e.to_string()))?;
        let handle_release: libloading::Symbol<'_, HandleReleaseFn> = library
            .get(b"heif_image_handle_release\0")
            .map_err(|e| codec_unavailable_error(format_label, &e.to_string()))?;
        let handle_width: libloading::Symbol<'_, HandleGetDimFn> = library
            .get(b"heif_image_handle_get_width\0")
            .map_err(|e| codec_unavailable_error(format_label, &e.to_string()))?;
        let handle_height: libloading::Symbol<'_, HandleGetDimFn> = library
            .get(b"heif_image_handle_get_height\0")
            .map_err(|e| codec_unavailable_error(format_label, &e.to_string()))?;
        let decode_image: libloading::Symbol<'_, DecodeImageFn> = library
            .get(b"heif_decode_image\0")
            .map_err(|e| codec_unavailable_error(format_label, &e.to_string()))?;
        let get_plane: libloading::Symbol<'_, ImageGetPlaneReadonlyFn> = library
            .get(b"heif_image_get_plane_readonly\0")
            .map_err(|e| codec_unavailable_error(format_label, &e.to_string()))?;
        let img_width: libloading::Symbol<'_, ImageGetDimFn> = library
            .get(b"heif_image_get_width\0")
            .map_err(|e| codec_unavailable_error(format_label, &e.to_string()))?;
        let img_height: libloading::Symbol<'_, ImageGetDimFn> = library
            .get(b"heif_image_get_height\0")
            .map_err(|e| codec_unavailable_error(format_label, &e.to_string()))?;
        let img_release: libloading::Symbol<'_, ImageReleaseFn> = library
            .get(b"heif_image_release\0")
            .map_err(|e| codec_unavailable_error(format_label, &e.to_string()))?;

        struct ContextGuard(*mut c_void, ContextFreeFn);
        impl Drop for ContextGuard {
            fn drop(&mut self) {
                if !self.0.is_null() {
                    unsafe { (self.1)(self.0) };
                }
            }
        }
        struct HandleGuard(*mut c_void, HandleReleaseFn);
        impl Drop for HandleGuard {
            fn drop(&mut self) {
                if !self.0.is_null() {
                    unsafe { (self.1)(self.0) };
                }
            }
        }
        struct ImageGuard(*mut c_void, ImageReleaseFn);
        impl Drop for ImageGuard {
            fn drop(&mut self) {
                if !self.0.is_null() {
                    unsafe { (self.1)(self.0) };
                }
            }
        }

        let ctx_ptr = ctx_alloc();
        if ctx_ptr.is_null() {
            return Err(BackendError::failed(
                "image_decode_failed",
                "libheif failed to allocate context",
            ));
        }
        let ctx = ContextGuard(ctx_ptr, *ctx_free);

        let err = read_mem(
            ctx.0,
            bytes.as_ptr().cast::<c_void>(),
            bytes.len(),
            std::ptr::null(),
        );
        if err.code != 0 {
            let msg = err.message_str();
            return if err.code == HEIF_ERROR_UNSUPPORTED_FILETYPE
                || err.code == HEIF_ERROR_UNSUPPORTED_FEATURE
            {
                Err(codec_unavailable_error(format_label, &msg))
            } else {
                Err(BackendError::failed("image_decode_failed", msg))
            };
        }

        let mut handle_ptr: *mut c_void = std::ptr::null_mut();
        let err = get_primary(ctx.0, &mut handle_ptr);
        if err.code != 0 || handle_ptr.is_null() {
            return Err(BackendError::failed(
                "image_decode_failed",
                err.message_str(),
            ));
        }
        let handle = HandleGuard(handle_ptr, *handle_release);

        // Enforce bounds BEFORE asking libheif to allocate full decoded pixel buffers.
        let est_w = u32::try_from(handle_width(handle.0)).unwrap_or(0);
        let est_h = u32::try_from(handle_height(handle.0)).unwrap_or(0);
        let _ = validate_dimensions(est_w, est_h)?;

        let mut image_ptr: *mut c_void = std::ptr::null_mut();
        let err = decode_image(
            handle.0,
            &mut image_ptr,
            HEIF_COLORSPACE_RGB,
            HEIF_CHROMA_INTERLEAVED_RGBA,
            std::ptr::null(),
        );
        if err.code != 0 || image_ptr.is_null() {
            let msg = err.message_str();
            return if err.code == HEIF_ERROR_UNSUPPORTED_FEATURE
                || err.code == HEIF_ERROR_DECODER_PLUGIN_ERROR
            {
                Err(codec_unavailable_error(format_label, &msg))
            } else {
                Err(BackendError::failed("image_decode_failed", msg))
            };
        }
        let image = ImageGuard(image_ptr, *img_release);

        let width = u32::try_from(img_width(image.0, HEIF_CHANNEL_INTERLEAVED)).unwrap_or(0);
        let height = u32::try_from(img_height(image.0, HEIF_CHANNEL_INTERLEAVED)).unwrap_or(0);
        let byte_len = validate_dimensions(width, height)?;

        let mut stride: c_int = 0;
        let plane = get_plane(image.0, HEIF_CHANNEL_INTERLEAVED, &mut stride);
        let row_bytes = (width as usize) * 4;
        if plane.is_null() || stride < row_bytes as c_int {
            return Err(BackendError::failed(
                "image_decode_failed",
                "libheif returned an invalid RGBA pixel plane",
            ));
        }

        let stride = stride as usize;
        let mut pixels = vec![0u8; byte_len];
        for row in 0..(height as usize) {
            let src = std::slice::from_raw_parts(plane.add(row * stride), row_bytes);
            let dst = &mut pixels[row * row_bytes..(row + 1) * row_bytes];
            dst.copy_from_slice(src);
        }

        RgbaImage::from_raw(width, height, pixels).ok_or_else(|| {
            BackendError::failed(
                "image_decode_failed",
                "Decoded pixel buffer size did not match image dimensions",
            )
        })
    }
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
fn decode_windows_wic(bytes: &[u8], format_label: &str) -> Result<RgbaImage, BackendError> {
    use windows::Win32::Graphics::Imaging::{
        CLSID_WICImagingFactory, GUID_WICPixelFormat32bppRGBA, IWICImagingFactory,
        WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnLoad,
    };
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
    };

    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).map_err(
                |err| codec_unavailable_error(format_label, &format!("WIC unavailable: {err}")),
            )?;
        let stream = factory
            .CreateStream()
            .map_err(|err| BackendError::failed("image_decode_failed", err.to_string()))?;
        stream
            .InitializeFromMemory(bytes)
            .map_err(|err| BackendError::failed("image_decode_failed", err.to_string()))?;
        let decoder = factory
            .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnLoad)
            .map_err(|err| {
                codec_unavailable_error(
                    format_label,
                    &format!("Install the Microsoft {format_label} Image Extension ({err})"),
                )
            })?;
        let frame = decoder
            .GetFrame(0)
            .map_err(|err| BackendError::failed("image_decode_failed", err.to_string()))?;
        let mut width = 0u32;
        let mut height = 0u32;
        frame
            .GetSize(&mut width, &mut height)
            .map_err(|err| BackendError::failed("image_decode_failed", err.to_string()))?;
        let byte_len = validate_dimensions(width, height)?;

        let converter = factory
            .CreateFormatConverter()
            .map_err(|err| BackendError::failed("image_decode_failed", err.to_string()))?;
        converter
            .Initialize(
                &frame,
                &GUID_WICPixelFormat32bppRGBA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .map_err(|err| BackendError::failed("image_decode_failed", err.to_string()))?;

        let stride = width.checked_mul(4).ok_or_else(|| {
            BackendError::failed("image_budget_exceeded", "Image stride overflow")
        })?;
        let mut pixels = vec![0u8; byte_len];
        converter
            .CopyPixels(std::ptr::null(), stride, &mut pixels)
            .map_err(|err| BackendError::failed("image_decode_failed", err.to_string()))?;

        RgbaImage::from_raw(width, height, pixels).ok_or_else(|| {
            BackendError::failed(
                "image_decode_failed",
                "Decoded pixel buffer size did not match image dimensions",
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_modern_image_extensions_case_insensitively() {
        for path in ["photo.heic", "IMG_001.HEIF", "hero.avif", "a/b/c.AVIF"] {
            assert!(is_modern_image_path(path), "{path} should be modern image");
        }
        for path in ["logo.png", "photo.jpg", "vector.svg", "notes.txt"] {
            assert!(
                !is_modern_image_path(path),
                "{path} should not be modern image"
            );
        }
    }

    #[test]
    fn empty_or_corrupt_modern_image_fails_closed() {
        let empty_err = decode_modern_image_rgba("sample.avif", &[]).unwrap_err();
        assert_eq!(empty_err.code, "image_decode_failed");

        let garbage_err = decode_modern_image_rgba("sample.heic", b"not-a-valid-heic").unwrap_err();
        assert!(
            garbage_err.code == "image_decode_failed"
                || garbage_err.code == "image_codec_unavailable",
            "unexpected error code: {}",
            garbage_err.code
        );
    }

    #[test]
    fn dimension_budget_rejects_oversize_images() {
        assert!(validate_dimensions(0, 100).is_err());
        assert!(validate_dimensions(IMAGE_MAX_DIMENSION + 1, 1).is_err());
        assert!(validate_dimensions(16_000, 16_000).is_err());
        assert_eq!(validate_dimensions(100, 50).unwrap(), 20_000);
    }
}
