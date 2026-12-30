//! Linux-only bounded font stack and in-window popup host policy.
//!
//! `gpui-pre-linux` builds its text system with `CosmicTextSystem::new`, which
//! enumerates every font installed on the machine. Vibex deliberately keeps the
//! process font database bounded — the bundled families plus the few system
//! faces the UI actually asks for — so this module keeps that policy in the
//! application by wrapping the platform's text system instead of patching GPUI.
//!
//! The wrapper also resolves the generic families the UI names directly
//! (`monospace`, `sans-serif`) to bundled families: a bounded database has no
//! fontconfig behind it to answer them, so `font_id` would otherwise fail.
//!
//! Finally, [`BoundedFontPlatform::open_window`] wraps each Linux window in
//! [`InWindowPopupWindow`], which suppresses [`PlatformWindow::popup_host`] so
//! `deferred(...).beyond_window()` popovers and menus render inside the main
//! window scene instead of spawning separate `xdg_popup` (Wayland) or
//! override-redirect (X11) surfaces. Separate OS popup surfaces incur an async
//! configure round-trip and per-popup wgpu swapchain setup on open, and Linux
//! compositors (such as Hyprland's `fadePopups`, KWin, Mutter, and picom) apply
//! slow window open/close fade animations and snapshot destroyed popups on
//! close, leaving sluggish fades and visible afterimages across popovers.

use std::any::Any;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::ptr::NonNull;
use std::rc::Rc;
use std::sync::{Arc, RwLock};

use anyhow::Result;
use futures_channel::oneshot;
use gpui::{
    A11yCallbacks, Action, ActivationPolicy, ActivityGuard, AnyWindowHandle, AppLifecyclePhase,
    Bounds, Capslock, ClipboardItem, ClipboardReadError, ComposedScene, Corners, CursorStyle,
    Decorations, DevicePixels, DispatchEventResult, ExternalDragPayload, Font, FontFallbacks,
    FontId, FontMetrics, FontRun, FontStyle, FontWeight, ForegroundExecutor, GlyphId, GpuSpecs,
    GraphicalEnvironment, Hsla, KeyDownEvent, KeybindingKeystroke, Keymap, LineLayout, Menu,
    MenuItem, MissingGlyphSink, NativeViewId, OwnedMenu, PathPromptOptions, Pixels, Platform,
    PlatformAtlas, PlatformCompositionSurface, PlatformDisplay, PlatformGestures, PlatformInfo,
    PlatformInput, PlatformInputHandler, PlatformKeyboardLayout, PlatformKeyboardMapper,
    PlatformPopupHost, PlatformSurfaceAttachment, PlatformTextSystem, PlatformWindow, Point,
    PowerMode, PromptButton, PromptLevel, RenderGlyphParams, RequestFrameOptions, ResizeEdge,
    Scene, Size, SystemNotification, SystemNotificationResponse, SystemWindowTab, Task,
    TextInputConfiguration, TextInputStateChange, TextRenderingMode, ThermalState,
    WindowAppearance, WindowBackgroundAppearance, WindowBounds, WindowButtonLayout,
    WindowControlArea, WindowControls, WindowDecorations, WindowInsets, WindowParams,
    WindowVisibility, WindowingRequest, accesskit, layer_shell,
};
use gpui_wgpu::CosmicTextSystem;
use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, WindowHandle,
};
use smallvec::SmallVec;

/// The family GPUI falls back to when a requested family is unavailable.
const SYSTEM_FONT_FALLBACK: &str = "IBM Plex Sans";
/// What the UI means by `monospace`. Shared with the theme's default code font
/// so the two cannot drift: a default the database cannot answer is a default
/// GPUI has to substitute.
const BUNDLED_CODE_FAMILY: &str = crate::assets::BUNDLED_CODE_FAMILY;
/// System families the UI relies on that are not bundled: emoji and the
/// symbol/fallback coverage DejaVu provides.
const REQUIRED_SYSTEM_FONT_FAMILIES: &[&str] = &["Noto Color Emoji", "DejaVu Sans"];
/// Maximum fontconfig weight value accepted as a regular system CJK face
/// (`FC_WEIGHT_BOOK = 75`, `FC_WEIGHT_REGULAR = 80`, `FC_WEIGHT_MEDIUM = 100`).
const MAX_FONTCONFIG_REGULAR_WEIGHT: f32 = 120.0;
/// Minimum fontconfig weight value accepted as a bold/semibold system CJK face
/// (`FC_WEIGHT_DEMIBOLD = 180`, `FC_WEIGHT_BOLD = 200`).
const MIN_FONTCONFIG_BOLD_WEIGHT: f32 = 180.0;
/// Weight ladder queried for the system's locale-matched CJK family so regular,
/// medium, semibold, and bold CJK fallback all share one family's metrics.
const SYSTEM_CJK_WEIGHT_PATTERNS: &[&str] = &["regular", "medium", "semibold", "bold"];
/// Regional suffixes commonly used by multi-script CJK collections (e.g. TTCs
/// that bundle SC/TC/HK/JP/KR faces in one file). Matched generically without
/// hardcoding any vendor or family name.
const KNOWN_CJK_REGIONAL_SUFFIXES: &[&str] =
    &["SC", "CN", "TC", "TW", "HK", "JP", "KR", "Hans", "Hant"];
/// Bit tags on `FontId` (all within the lower 31 bits so `gpui-fast`'s
/// `(font_id.0 as u64) << 32` glyph cache key never truncates them) marking a
/// font whose missing glyphs should route to the paired multi-weight system CJK
/// family at the caller's requested weight bucket and style.
const CJK_FALLBACK_TAG_BIT: usize = 1 << 30;
const CJK_ITALIC_TAG_BIT: usize = 1 << 29;
const CJK_WEIGHT_BUCKET_SHIFT: usize = 27;
const CJK_WEIGHT_BUCKET_MASK: usize = 0b11 << CJK_WEIGHT_BUCKET_SHIFT;
const FONT_ID_TAG_MASK: usize = CJK_FALLBACK_TAG_BIT | CJK_ITALIC_TAG_BIT | CJK_WEIGHT_BUCKET_MASK;

/// Discrete weight ladder routed to the paired system CJK fallback family.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
enum CjkWeightBucket {
    Normal = 0,
    Medium = 1,
    SemiBold = 2,
    Bold = 3,
}

impl CjkWeightBucket {
    const COUNT: usize = 4;

    const fn from_font_weight(weight: FontWeight) -> Self {
        if weight.0 < 450.0 {
            Self::Normal
        } else if weight.0 < 550.0 {
            Self::Medium
        } else if weight.0 < 650.0 {
            Self::SemiBold
        } else {
            Self::Bold
        }
    }

    const fn from_bits(bits: usize) -> Self {
        match bits & 0b11 {
            0 => Self::Normal,
            1 => Self::Medium,
            2 => Self::SemiBold,
            _ => Self::Bold,
        }
    }

    const fn to_font_weight(self) -> FontWeight {
        match self {
            Self::Normal => FontWeight::NORMAL,
            Self::Medium => FontWeight::MEDIUM,
            Self::SemiBold => FontWeight::SEMIBOLD,
            Self::Bold => FontWeight::BOLD,
        }
    }
}

/// The bundled monospace family, for callers outside this module that have to
/// agree with the `monospace` alias this wrapper resolves.
pub fn bundled_code_family() -> &'static str {
    BUNDLED_CODE_FAMILY
}

/// Wraps the platform's text system so the font database stays bounded, the
/// generic family names resolve to bundled families, and CJK fallback across
/// every weight bucket (`Normal`, `Medium`, `SemiBold`, `Bold`) routes to one
/// paired system CJK family when available (keeping glyphs covered by the
/// user's primary font on that primary font and falling back uniformly to
/// bundled `WenQuanYi Micro Hei` when no multi-weight system CJK family exists).
struct BoundedTextSystem {
    inner: CosmicTextSystem,
    /// Locale-matched system CJK family that provides both regular and
    /// semibold/bold faces in the same family, if installed on the host.
    cjk_fallback_family: Option<String>,
    /// Cached `(normal_style, italic_style)` CJK `FontId`s indexed by
    /// [`CjkWeightBucket`], cleared whenever `add_fonts` invalidates
    /// `CosmicTextSystem`'s caches.
    cjk_font_ids: RwLock<Option<[(FontId, FontId); CjkWeightBucket::COUNT]>>,
    /// Cached printable-ASCII (`0x20..=0x7E`) coverage per untagged `FontId`
    /// so ASCII runs avoid per-character lock acquisitions in `layout_line`.
    ascii_coverage: RwLock<HashMap<FontId, bool>>,
}

impl BoundedTextSystem {
    /// Resolves the family names the UI passes in for generic families. Mirrors
    /// what the bundled font set can actually answer: Lilex is the bundled
    /// monospace face, and the system fallback is the bundled sans face.
    fn mapped_family(name: &str) -> &str {
        if name.eq_ignore_ascii_case("monospace") {
            BUNDLED_CODE_FAMILY
        } else if name.eq_ignore_ascii_case("sans-serif") {
            SYSTEM_FONT_FALLBACK
        } else {
            name
        }
    }

    fn mapped_font(font: &Font) -> Font {
        let mut mapped = font.clone();
        mapped.family = Self::mapped_family(&font.family).into();
        if let Some(fallbacks) = font.fallbacks.as_ref() {
            mapped.fallbacks = Some(FontFallbacks::from_fonts(
                fallbacks
                    .fallback_list()
                    .iter()
                    .map(|family| Self::mapped_family(family).to_string())
                    .collect(),
            ));
        }
        mapped
    }

    #[inline]
    fn tag_font_id(inner_id: FontId, bucket: CjkWeightBucket, italic: bool) -> FontId {
        let italic_bit = if italic { CJK_ITALIC_TAG_BIT } else { 0 };
        FontId(
            inner_id.0
                | CJK_FALLBACK_TAG_BIT
                | ((bucket as usize) << CJK_WEIGHT_BUCKET_SHIFT)
                | italic_bit,
        )
    }

    #[inline]
    fn untag_font_id(font_id: FontId) -> FontId {
        FontId(font_id.0 & !FONT_ID_TAG_MASK)
    }

    #[inline]
    fn is_cjk_tagged(font_id: FontId) -> bool {
        font_id.0 & CJK_FALLBACK_TAG_BIT != 0
    }

    #[inline]
    fn cjk_weight_bucket(font_id: FontId) -> CjkWeightBucket {
        CjkWeightBucket::from_bits(font_id.0 >> CJK_WEIGHT_BUCKET_SHIFT)
    }

    #[inline]
    fn is_italic_tagged(font_id: FontId) -> bool {
        font_id.0 & CJK_ITALIC_TAG_BIT != 0
    }

    fn untag_render_params(params: &RenderGlyphParams) -> RenderGlyphParams {
        let mut untagged = params.clone();
        untagged.font_id = Self::untag_font_id(params.font_id);
        untagged
    }

    fn resolve_cjk_font_ids(
        inner: &CosmicTextSystem,
        family: &str,
    ) -> Option<[(FontId, FontId); CjkWeightBucket::COUNT]> {
        let resolve = |bucket: CjkWeightBucket| -> Option<(FontId, FontId)> {
            let mut font = gpui::font(family);
            font.weight = bucket.to_font_weight();
            let normal_id = inner.font_id(&font).ok()?;
            let mut italic_font = font;
            italic_font.style = FontStyle::Italic;
            let italic_id = inner.font_id(&italic_font).unwrap_or(normal_id);
            Some((normal_id, italic_id))
        };

        Some([
            resolve(CjkWeightBucket::Normal)?,
            resolve(CjkWeightBucket::Medium)?,
            resolve(CjkWeightBucket::SemiBold)?,
            resolve(CjkWeightBucket::Bold)?,
        ])
    }

    fn cjk_font_id(&self, bucket: CjkWeightBucket, italic: bool) -> Option<FontId> {
        let family = self.cjk_fallback_family.as_deref()?;
        if let Some(table) = *self
            .cjk_font_ids
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
        {
            let (normal_id, italic_id) = table[bucket as usize];
            return Some(if italic { italic_id } else { normal_id });
        }

        let table = Self::resolve_cjk_font_ids(&self.inner, family)?;
        *self
            .cjk_font_ids
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(table);
        let (normal_id, italic_id) = table[bucket as usize];
        Some(if italic { italic_id } else { normal_id })
    }

    fn covers_printable_ascii(&self, font_id: FontId) -> bool {
        if let Some(&covered) = self
            .ascii_coverage
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&font_id)
        {
            return covered;
        }

        let covered = (0x20u8..=0x7Eu8)
            .all(|byte| self.inner.glyph_for_char(font_id, byte as char).is_some());
        self.ascii_coverage
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(font_id, covered);
        covered
    }
}

impl PlatformTextSystem for BoundedTextSystem {
    fn add_fonts(&self, fonts: Vec<Cow<'static, [u8]>>) -> Result<()> {
        let result = self.inner.add_fonts(fonts);
        *self
            .cjk_font_ids
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        self.ascii_coverage
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
        if result.is_ok() {
            super::bump_font_table_generation();
        }
        result
    }

    fn set_missing_glyph_sink(&self, sink: Option<Arc<dyn MissingGlyphSink>>) {
        self.inner.set_missing_glyph_sink(sink);
    }

    fn all_font_names(&self) -> Vec<String> {
        self.inner.all_font_names()
    }

    fn font_id(&self, descriptor: &Font) -> Result<FontId> {
        let mapped = Self::mapped_font(descriptor);
        let inner_id = self.inner.font_id(&mapped)?;
        if let Some(cjk_family) = self.cjk_fallback_family.as_deref()
            && !mapped.family.eq_ignore_ascii_case(cjk_family)
            && inner_id.0 & FONT_ID_TAG_MASK == 0
        {
            let bucket = CjkWeightBucket::from_font_weight(descriptor.weight);
            let italic = matches!(descriptor.style, FontStyle::Italic | FontStyle::Oblique);
            return Ok(Self::tag_font_id(inner_id, bucket, italic));
        }
        Ok(inner_id)
    }

    fn prewarm_fonts(&self, font_ids: &[FontId]) {
        if font_ids.iter().any(|&id| Self::is_cjk_tagged(id)) {
            let untagged: SmallVec<[FontId; 8]> =
                font_ids.iter().map(|&id| Self::untag_font_id(id)).collect();
            self.inner.prewarm_fonts(&untagged);
        } else {
            self.inner.prewarm_fonts(font_ids);
        }
    }

    fn font_metrics(&self, font_id: FontId) -> FontMetrics {
        self.inner.font_metrics(Self::untag_font_id(font_id))
    }

    fn typographic_bounds(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Bounds<f32>> {
        self.inner
            .typographic_bounds(Self::untag_font_id(font_id), glyph_id)
    }

    fn advance(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Size<f32>> {
        self.inner.advance(Self::untag_font_id(font_id), glyph_id)
    }

    fn glyph_for_char(&self, font_id: FontId, ch: char) -> Option<GlyphId> {
        self.inner.glyph_for_char(Self::untag_font_id(font_id), ch)
    }

    fn glyph_raster_bounds(&self, params: &RenderGlyphParams) -> Result<Bounds<DevicePixels>> {
        if Self::is_cjk_tagged(params.font_id) {
            self.inner
                .glyph_raster_bounds(&Self::untag_render_params(params))
        } else {
            self.inner.glyph_raster_bounds(params)
        }
    }

    fn rasterize_glyph(
        &self,
        params: &RenderGlyphParams,
        raster_bounds: Bounds<DevicePixels>,
    ) -> Result<(Size<DevicePixels>, Vec<u8>)> {
        if Self::is_cjk_tagged(params.font_id) {
            self.inner
                .rasterize_glyph(&Self::untag_render_params(params), raster_bounds)
        } else {
            self.inner.rasterize_glyph(params, raster_bounds)
        }
    }

    fn layout_line(&self, text: &str, font_size: Pixels, runs: &[FontRun]) -> LineLayout {
        if !runs.iter().any(|run| Self::is_cjk_tagged(run.font_id)) {
            return self.inner.layout_line(text, font_size, runs);
        }

        let mut expanded: SmallVec<[FontRun; 8]> = SmallVec::with_capacity(runs.len() * 2);
        let mut offset = 0usize;
        for run in runs {
            let run_end = (offset + run.len).min(text.len());
            if !Self::is_cjk_tagged(run.font_id) {
                expanded.push(*run);
                offset = run_end;
                continue;
            }

            let inner_id = Self::untag_font_id(run.font_id);
            let bucket = Self::cjk_weight_bucket(run.font_id);
            let Some(cjk_id) = self.cjk_font_id(bucket, Self::is_italic_tagged(run.font_id)) else {
                expanded.push(FontRun {
                    len: run.len,
                    font_id: inner_id,
                });
                offset = run_end;
                continue;
            };

            let Some(segment) = text.get(offset..run_end) else {
                expanded.push(FontRun {
                    len: run.len,
                    font_id: inner_id,
                });
                offset = run_end;
                continue;
            };

            let ascii_covered = self.covers_printable_ascii(inner_id);
            if ascii_covered && segment.is_ascii() {
                expanded.push(FontRun {
                    len: run.len,
                    font_id: inner_id,
                });
                offset = run_end;
                continue;
            }

            let mut current_font_id: Option<FontId> = None;
            let mut current_len = 0usize;
            for ch in segment.chars() {
                let target_id = if (ch.is_ascii() && (ascii_covered || ch.is_ascii_control()))
                    || self.inner.glyph_for_char(inner_id, ch).is_some()
                {
                    inner_id
                } else if self.inner.glyph_for_char(cjk_id, ch).is_some() {
                    cjk_id
                } else {
                    inner_id
                };
                if current_font_id == Some(target_id) {
                    current_len += ch.len_utf8();
                } else {
                    if let Some(prev_id) = current_font_id
                        && current_len > 0
                    {
                        expanded.push(FontRun {
                            len: current_len,
                            font_id: prev_id,
                        });
                    }
                    current_font_id = Some(target_id);
                    current_len = ch.len_utf8();
                }
            }
            if let Some(prev_id) = current_font_id
                && current_len > 0
            {
                expanded.push(FontRun {
                    len: current_len,
                    font_id: prev_id,
                });
            }
            if run_end < offset + run.len {
                expanded.push(FontRun {
                    len: (offset + run.len) - run_end,
                    font_id: inner_id,
                });
            }
            offset = run_end;
        }

        self.inner.layout_line(text, font_size, &expanded)
    }

    fn recommended_rendering_mode(&self, font_id: FontId, font_size: Pixels) -> TextRenderingMode {
        self.inner
            .recommended_rendering_mode(Self::untag_font_id(font_id), font_size)
    }

    fn glyph_dilation_for_color(&self, color: Hsla) -> u8 {
        self.inner.glyph_dilation_for_color(color)
    }
}

/// Wraps a Linux [`PlatformWindow`] so `gpui-fast`'s `beyond_window` layers
/// fall back to in-window deferred rendering instead of creating separate
/// Wayland `xdg_popup` or X11 override-redirect popup surfaces.
struct InWindowPopupWindow {
    inner: Box<dyn PlatformWindow>,
}

impl HasWindowHandle for InWindowPopupWindow {
    fn window_handle(&self) -> std::result::Result<WindowHandle<'_>, HandleError> {
        self.inner.window_handle()
    }
}

impl HasDisplayHandle for InWindowPopupWindow {
    fn display_handle(&self) -> std::result::Result<DisplayHandle<'_>, HandleError> {
        self.inner.display_handle()
    }
}

impl PlatformWindow for InWindowPopupWindow {
    fn bounds(&self) -> Bounds<Pixels> {
        self.inner.bounds()
    }

    fn is_maximized(&self) -> bool {
        self.inner.is_maximized()
    }

    fn window_bounds(&self) -> WindowBounds {
        self.inner.window_bounds()
    }

    fn content_size(&self) -> Size<Pixels> {
        self.inner.content_size()
    }

    fn visual_viewport_bounds(&self) -> Bounds<Pixels> {
        self.inner.visual_viewport_bounds()
    }

    fn on_visual_viewport_changed(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_visual_viewport_changed(callback);
    }

    fn prepare_frame(&self) -> bool {
        self.inner.prepare_frame()
    }

    fn resize(&mut self, size: Size<Pixels>) {
        self.inner.resize(size);
    }

    fn scale_factor(&self) -> f32 {
        self.inner.scale_factor()
    }

    fn appearance(&self) -> WindowAppearance {
        self.inner.appearance()
    }

    fn display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        self.inner.display()
    }

    fn mouse_position(&self) -> Point<Pixels> {
        self.inner.mouse_position()
    }

    fn modifiers(&self) -> gpui::Modifiers {
        self.inner.modifiers()
    }

    fn capslock(&self) -> Capslock {
        self.inner.capslock()
    }

    fn set_input_handler(&mut self, input_handler: PlatformInputHandler) {
        self.inner.set_input_handler(input_handler);
    }

    fn take_input_handler(&mut self) -> Option<PlatformInputHandler> {
        self.inner.take_input_handler()
    }

    fn set_text_input_configuration(&mut self, configuration: TextInputConfiguration) {
        self.inner.set_text_input_configuration(configuration);
    }

    fn prompt(
        &self,
        level: PromptLevel,
        msg: &str,
        detail: Option<&str>,
        answers: &[PromptButton],
    ) -> Option<oneshot::Receiver<usize>> {
        self.inner.prompt(level, msg, detail, answers)
    }

    fn activate(&self) {
        self.inner.activate();
    }

    fn request_attention(&self) {
        self.inner.request_attention();
    }

    fn is_active(&self) -> bool {
        self.inner.is_active()
    }

    fn visibility(&self) -> WindowVisibility {
        self.inner.visibility()
    }

    fn is_hovered(&self) -> bool {
        self.inner.is_hovered()
    }

    fn background_appearance(&self) -> WindowBackgroundAppearance {
        self.inner.background_appearance()
    }

    fn set_title(&mut self, title: &str) {
        self.inner.set_title(title);
    }

    fn set_background_appearance(&self, background_appearance: WindowBackgroundAppearance) {
        self.inner.set_background_appearance(background_appearance);
    }

    fn minimize(&self) {
        self.inner.minimize();
    }

    fn zoom(&self) {
        self.inner.zoom();
    }

    fn toggle_fullscreen(&self) {
        self.inner.toggle_fullscreen();
    }

    fn is_fullscreen(&self) -> bool {
        self.inner.is_fullscreen()
    }

    fn debug_state(&self) -> serde_json::Value {
        self.inner.debug_state()
    }

    fn frame_waker(&self) -> Option<Rc<dyn Fn()>> {
        self.inner.frame_waker()
    }

    fn on_request_frame(&self, callback: Box<dyn FnMut(RequestFrameOptions)>) {
        self.inner.on_request_frame(callback);
    }

    fn on_input(&self, callback: Box<dyn FnMut(PlatformInput) -> DispatchEventResult>) {
        self.inner.on_input(callback);
    }

    fn on_active_status_change(&self, callback: Box<dyn FnMut(bool)>) {
        self.inner.on_active_status_change(callback);
    }

    fn on_visibility_change(&self, callback: Box<dyn FnMut(WindowVisibility)>) {
        self.inner.on_visibility_change(callback);
    }

    fn on_hover_status_change(&self, callback: Box<dyn FnMut(bool)>) {
        self.inner.on_hover_status_change(callback);
    }

    fn on_resize(&self, callback: Box<dyn FnMut(Size<Pixels>, f32)>) {
        self.inner.on_resize(callback);
    }

    fn on_moved(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_moved(callback);
    }

    fn on_display_changed(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_display_changed(callback);
    }

    fn on_should_close(&self, callback: Box<dyn FnMut() -> bool>) {
        self.inner.on_should_close(callback);
    }

    fn on_hit_test_window_control(&self, callback: Box<dyn FnMut() -> Option<WindowControlArea>>) {
        self.inner.on_hit_test_window_control(callback);
    }

    fn on_close(&self, callback: Box<dyn FnOnce()>) {
        self.inner.on_close(callback);
    }

    unsafe fn attach_native_view(
        &self,
        id: NativeViewId,
        view: NonNull<c_void>,
    ) -> Option<Box<dyn Any>> {
        // SAFETY: Caller upholds the `PlatformWindow::attach_native_view` contract.
        unsafe { self.inner.attach_native_view(id, view) }
    }

    fn set_focused_native_view(&self, id: Option<NativeViewId>) {
        self.inner.set_focused_native_view(id);
    }

    fn on_hit_test_native_view(
        &self,
        callback: Box<dyn FnMut(Point<Pixels>) -> Option<NativeViewId>>,
    ) {
        self.inner.on_hit_test_native_view(callback);
    }

    fn on_native_view_focused(&self, callback: Box<dyn FnMut(NativeViewId)>) {
        self.inner.on_native_view_focused(callback);
    }

    fn on_key_down_before_native_view(&self, callback: Box<dyn FnMut(KeyDownEvent) -> bool>) {
        self.inner.on_key_down_before_native_view(callback);
    }

    fn on_appearance_changed(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_appearance_changed(callback);
    }

    fn on_button_layout_changed(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_button_layout_changed(callback);
    }

    fn draw(&self, scene: &Scene) {
        self.inner.draw(scene);
    }

    fn draw_composed(&self, scene: ComposedScene<'_>) {
        self.inner.draw_composed(scene);
    }

    fn enable_window_composition(&self) -> Result<()> {
        self.inner.enable_window_composition()
    }

    fn create_native_surface(&self) -> Result<Rc<dyn PlatformSurfaceAttachment>> {
        self.inner.create_native_surface()
    }

    fn set_composition_order(&self, fast_surfaces: &[PlatformCompositionSurface]) -> Result<()> {
        self.inner.set_composition_order(fast_surfaces)
    }

    fn popup_host(&self) -> Option<&dyn PlatformPopupHost> {
        None
    }

    fn schedule_frame(&self) {
        self.inner.schedule_frame();
    }

    fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        self.inner.sprite_atlas()
    }

    fn is_subpixel_rendering_supported(&self) -> bool {
        self.inner.is_subpixel_rendering_supported()
    }

    fn get_title(&self) -> String {
        self.inner.get_title()
    }

    fn tabbed_windows(&self) -> Option<Vec<SystemWindowTab>> {
        self.inner.tabbed_windows()
    }

    fn tab_bar_visible(&self) -> bool {
        self.inner.tab_bar_visible()
    }

    fn set_edited(&mut self, edited: bool) {
        self.inner.set_edited(edited);
    }

    fn set_document_path(&self, path: Option<&Path>) {
        self.inner.set_document_path(path);
    }

    fn can_preview_files(&self) -> bool {
        self.inner.can_preview_files()
    }

    fn preview_file(&self, path: &Path, dismiss_keystrokes: Vec<KeybindingKeystroke>) {
        self.inner.preview_file(path, dismiss_keystrokes);
    }

    fn toggle_simple_fullscreen(&self) {
        self.inner.toggle_simple_fullscreen();
    }

    fn is_simple_fullscreen(&self) -> bool {
        self.inner.is_simple_fullscreen()
    }

    fn show_character_palette(&self) {
        self.inner.show_character_palette();
    }

    fn titlebar_double_click(&self, is_resizable: bool, is_minimizable: bool) {
        self.inner
            .titlebar_double_click(is_resizable, is_minimizable);
    }

    fn on_move_tab_to_new_window(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_move_tab_to_new_window(callback);
    }

    fn on_merge_all_windows(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_merge_all_windows(callback);
    }

    fn on_select_previous_tab(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_select_previous_tab(callback);
    }

    fn on_select_next_tab(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_select_next_tab(callback);
    }

    fn on_toggle_tab_bar(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_toggle_tab_bar(callback);
    }

    fn merge_all_windows(&self) {
        self.inner.merge_all_windows();
    }

    fn move_tab_to_new_window(&self) {
        self.inner.move_tab_to_new_window();
    }

    fn toggle_window_tab_overview(&self) {
        self.inner.toggle_window_tab_overview();
    }

    fn set_tabbing_identifier(&self, identifier: Option<String>) {
        self.inner.set_tabbing_identifier(identifier);
    }

    fn native_window_state(&self) -> Option<Vec<u8>> {
        self.inner.native_window_state()
    }

    fn restore_native_window_state(&self, state: &[u8]) {
        self.inner.restore_native_window_state(state);
    }

    fn inner_window_bounds(&self) -> WindowBounds {
        self.inner.inner_window_bounds()
    }

    fn request_decorations(&self, decorations: WindowDecorations) {
        self.inner.request_decorations(decorations);
    }

    fn show_window_menu(&self, position: Point<Pixels>) {
        self.inner.show_window_menu(position);
    }

    fn start_window_move(&self) {
        self.inner.start_window_move();
    }

    fn can_start_external_drag(&self) -> bool {
        self.inner.can_start_external_drag()
    }

    fn start_external_drag(&self, payload: &ExternalDragPayload) -> bool {
        self.inner.start_external_drag(payload)
    }

    fn start_window_resize(&self, edge: ResizeEdge) {
        self.inner.start_window_resize(edge);
    }

    fn set_exclusive_zone(&self, zone: Pixels) {
        self.inner.set_exclusive_zone(zone);
    }

    fn set_exclusive_edge(&self, edge: layer_shell::Anchor) {
        self.inner.set_exclusive_edge(edge);
    }

    fn set_input_region(&self, region: Option<&[Bounds<Pixels>]>) {
        self.inner.set_input_region(region);
    }

    fn window_decorations(&self) -> Decorations {
        self.inner.window_decorations()
    }

    fn set_app_id(&mut self, app_id: &str) {
        self.inner.set_app_id(app_id);
    }

    fn map_window(&mut self) -> anyhow::Result<()> {
        self.inner.map_window()
    }

    fn window_controls(&self) -> WindowControls {
        self.inner.window_controls()
    }

    fn set_client_inset(&self, inset: Pixels) {
        self.inner.set_client_inset(inset);
    }

    fn set_client_corner_radii(&self, radii: Corners<Pixels>) {
        self.inner.set_client_corner_radii(radii);
    }

    fn gpu_specs(&self) -> Option<GpuSpecs> {
        self.inner.gpu_specs()
    }

    fn update_ime_position(&self, bounds: Bounds<Pixels>) {
        self.inner.update_ime_position(bounds);
    }

    fn insets(&self) -> WindowInsets {
        self.inner.insets()
    }

    fn on_insets_changed(&self, callback: Box<dyn FnMut(WindowInsets)>) {
        self.inner.on_insets_changed(callback);
    }

    fn set_back_handler(&self, callback: Box<dyn FnMut()>) {
        self.inner.set_back_handler(callback);
    }

    fn set_back_enabled(&self, enabled: bool) {
        self.inner.set_back_enabled(enabled);
    }

    fn show_soft_keyboard(&self) {
        self.inner.show_soft_keyboard();
    }

    fn hide_soft_keyboard(&self) {
        self.inner.hide_soft_keyboard();
    }

    fn text_input_state_changed(&self, change: TextInputStateChange) {
        self.inner.text_input_state_changed(change);
    }

    fn play_system_bell(&self) {
        self.inner.play_system_bell();
    }

    fn a11y_init(&self, callbacks: A11yCallbacks) {
        self.inner.a11y_init(callbacks);
    }

    fn a11y_tree_update(&self, tree_update: accesskit::TreeUpdate) {
        self.inner.a11y_tree_update(tree_update);
    }

    fn a11y_update_window_bounds(&self) {
        self.inner.a11y_update_window_bounds();
    }
}

/// Delegates every [`Platform`] call to the real Linux platform, installing the
/// bounded text system and keeping popovers inside the main window scene.
struct BoundedFontPlatform {
    inner: Rc<dyn Platform>,
    text_system: Arc<dyn PlatformTextSystem>,
}

impl Platform for BoundedFontPlatform {
    /// The host identity GPUI reads its keyboard conventions from — which key
    /// is "secondary", how a keystroke is spelled — so it must be the real
    /// platform's, not a guess made here.
    fn platform_info(&self) -> PlatformInfo {
        self.inner.platform_info()
    }

    fn foreground_executor(&self) -> ForegroundExecutor {
        self.inner.foreground_executor()
    }

    fn text_system(&self) -> Arc<dyn PlatformTextSystem> {
        self.text_system.clone()
    }

    fn run(&self, on_finish_launching: Box<dyn 'static + FnOnce()>) {
        self.inner.run(on_finish_launching)
    }

    fn quit(&self) {
        self.inner.quit()
    }

    fn set_initial_windowing(&self, request: WindowingRequest) {
        self.inner.set_initial_windowing(request)
    }

    fn request_windowing(&self, request: WindowingRequest) -> Task<anyhow::Result<()>> {
        self.inner.request_windowing(request)
    }

    fn restart(&self, binary_path: Option<PathBuf>, arguments: Vec<std::ffi::OsString>) {
        self.inner.restart(binary_path, arguments)
    }

    fn activate(&self, ignoring_other_apps: bool) {
        self.inner.activate(ignoring_other_apps)
    }

    fn set_activation_policy(&self, policy: ActivationPolicy) {
        self.inner.set_activation_policy(policy)
    }

    fn hide(&self) {
        self.inner.hide()
    }

    fn hide_other_apps(&self) {
        self.inner.hide_other_apps()
    }

    fn unhide_other_apps(&self) {
        self.inner.unhide_other_apps()
    }

    fn displays(&self) -> Vec<Rc<dyn PlatformDisplay>> {
        self.inner.displays()
    }

    fn primary_display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        self.inner.primary_display()
    }

    /// Forwarded like every other call: the wrapper only replaces the text
    /// system, so display changes still come from the real Linux platform.
    fn on_displays_changed(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_displays_changed(callback)
    }

    fn active_window(&self) -> Option<AnyWindowHandle> {
        self.inner.active_window()
    }

    fn window_stack(&self) -> Option<Vec<AnyWindowHandle>> {
        self.inner.window_stack()
    }

    fn open_window(
        &self,
        handle: AnyWindowHandle,
        options: WindowParams,
    ) -> anyhow::Result<Box<dyn PlatformWindow>> {
        self.inner.open_window(handle, options).map(|window| {
            Box::new(InWindowPopupWindow { inner: window }) as Box<dyn PlatformWindow>
        })
    }

    fn window_appearance(&self) -> WindowAppearance {
        self.inner.window_appearance()
    }

    fn set_window_appearance(&self, appearance: Option<WindowAppearance>) {
        self.inner.set_window_appearance(appearance)
    }

    fn button_layout(&self) -> Option<WindowButtonLayout> {
        self.inner.button_layout()
    }

    fn text_scale_factor(&self) -> f32 {
        self.inner.text_scale_factor()
    }

    fn on_text_scale_factor_change(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_text_scale_factor_change(callback)
    }

    fn open_url(&self, url: &str) {
        self.inner.open_url(url)
    }

    fn on_open_urls(&self, callback: Box<dyn FnMut(Vec<String>)>) {
        self.inner.on_open_urls(callback)
    }

    fn register_url_scheme(&self, url: &str) -> Task<Result<()>> {
        self.inner.register_url_scheme(url)
    }

    fn prompt_for_paths(
        &self,
        options: PathPromptOptions,
    ) -> oneshot::Receiver<Result<Option<Vec<PathBuf>>>> {
        self.inner.prompt_for_paths(options)
    }

    fn prompt_for_new_path(
        &self,
        directory: &Path,
        suggested_name: Option<&str>,
    ) -> oneshot::Receiver<Result<Option<PathBuf>>> {
        self.inner.prompt_for_new_path(directory, suggested_name)
    }

    fn can_select_mixed_files_and_dirs(&self) -> bool {
        self.inner.can_select_mixed_files_and_dirs()
    }

    fn reveal_path(&self, path: &Path) {
        self.inner.reveal_path(path)
    }

    fn open_with_system(&self, path: &Path) {
        self.inner.open_with_system(path)
    }

    fn on_quit(&self, callback: Box<dyn FnMut() -> bool>) {
        self.inner.on_quit(callback)
    }

    fn on_reopen(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_reopen(callback)
    }

    fn on_system_sleep(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_system_sleep(callback)
    }

    fn on_system_wake(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_system_wake(callback)
    }

    fn on_app_lifecycle(&self, callback: Box<dyn FnMut(AppLifecyclePhase)>) {
        self.inner.on_app_lifecycle(callback)
    }

    fn on_memory_warning(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_memory_warning(callback)
    }

    fn gestures(&self) -> Option<Rc<dyn PlatformGestures>> {
        self.inner.gestures()
    }

    fn set_menus(&self, menus: Vec<Menu>, keymap: &Keymap) {
        self.inner.set_menus(menus, keymap)
    }

    fn get_menus(&self) -> Option<Vec<OwnedMenu>> {
        self.inner.get_menus()
    }

    fn set_dock_menu(&self, menu: Vec<MenuItem>, keymap: &Keymap) {
        self.inner.set_dock_menu(menu, keymap)
    }

    fn perform_dock_menu_action(&self, action: usize) {
        self.inner.perform_dock_menu_action(action)
    }

    fn add_recent_document(&self, path: &Path) {
        self.inner.add_recent_document(path)
    }

    fn update_jump_list(
        &self,
        menus: Vec<MenuItem>,
        entries: Vec<SmallVec<[PathBuf; 2]>>,
    ) -> Task<Vec<SmallVec<[PathBuf; 2]>>> {
        self.inner.update_jump_list(menus, entries)
    }

    fn on_app_menu_action(&self, callback: Box<dyn FnMut(&dyn Action)>) {
        self.inner.on_app_menu_action(callback)
    }

    fn on_will_open_app_menu(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_will_open_app_menu(callback)
    }

    fn on_validate_app_menu_command(&self, callback: Box<dyn FnMut(&dyn Action) -> bool>) {
        self.inner.on_validate_app_menu_command(callback)
    }

    fn debug_state(&self) -> serde_json::Value {
        self.inner.debug_state()
    }

    fn thermal_state(&self) -> ThermalState {
        self.inner.thermal_state()
    }

    fn on_thermal_state_change(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_thermal_state_change(callback)
    }

    fn prevent_idle_sleep(&self, reason: &str) -> Task<Result<ActivityGuard>> {
        self.inner.prevent_idle_sleep(reason)
    }

    /// Forwarded rather than left to the trait default: the Linux platform reads
    /// the power profile from power-profiles-daemon, and GPUI's low-power frame
    /// limit only engages when this reports `LowPower`. The default would answer
    /// `Unknown` for the life of the process.
    fn power_mode(&self) -> PowerMode {
        self.inner.power_mode()
    }

    fn on_power_mode_change(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_power_mode_change(callback)
    }

    fn set_app_identity(&self, identifier: &str, name: &str) {
        self.inner.set_app_identity(identifier, name)
    }

    fn show_system_notification(&self, notification: SystemNotification) {
        self.inner.show_system_notification(notification)
    }

    fn dismiss_system_notification(&self, tag: &str) -> Task<()> {
        self.inner.dismiss_system_notification(tag)
    }

    fn on_system_notification_response(
        &self,
        callback: Box<dyn FnMut(SystemNotificationResponse)>,
    ) {
        self.inner.on_system_notification_response(callback)
    }

    fn compositor_name(&self) -> &'static str {
        self.inner.compositor_name()
    }

    fn graphical_environment(&self) -> Option<GraphicalEnvironment> {
        self.inner.graphical_environment()
    }

    fn app_path(&self) -> Result<PathBuf> {
        self.inner.app_path()
    }

    fn path_for_auxiliary_executable(&self, name: &str) -> Result<PathBuf> {
        self.inner.path_for_auxiliary_executable(name)
    }

    fn set_cursor_style(&self, style: CursorStyle) {
        self.inner.set_cursor_style(style)
    }

    fn hide_cursor_until_mouse_moves(&self) {
        self.inner.hide_cursor_until_mouse_moves()
    }

    fn is_cursor_visible(&self) -> bool {
        self.inner.is_cursor_visible()
    }

    fn should_auto_hide_scrollbars(&self) -> bool {
        self.inner.should_auto_hide_scrollbars()
    }

    fn read_from_clipboard(&self) -> Option<ClipboardItem> {
        self.inner.read_from_clipboard()
    }

    fn write_to_clipboard(&self, item: ClipboardItem) {
        self.inner.write_to_clipboard(item)
    }

    fn read_from_clipboard_async(&self) -> Task<Result<Option<ClipboardItem>, ClipboardReadError>> {
        self.inner.read_from_clipboard_async()
    }

    fn read_from_primary(&self) -> Option<ClipboardItem> {
        self.inner.read_from_primary()
    }

    fn write_to_primary(&self, item: ClipboardItem) {
        self.inner.write_to_primary(item)
    }

    fn write_credentials(&self, url: &str, username: &str, password: &[u8]) -> Task<Result<()>> {
        self.inner.write_credentials(url, username, password)
    }

    fn read_credentials(&self, url: &str) -> Task<Result<Option<(String, Vec<u8>)>>> {
        self.inner.read_credentials(url)
    }

    fn delete_credentials(&self, url: &str) -> Task<Result<()>> {
        self.inner.delete_credentials(url)
    }

    fn keyboard_layout(&self) -> Box<dyn PlatformKeyboardLayout> {
        self.inner.keyboard_layout()
    }

    fn keyboard_mapper(&self) -> Rc<dyn PlatformKeyboardMapper> {
        self.inner.keyboard_mapper()
    }

    fn on_keyboard_layout_change(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_keyboard_layout_change(callback)
    }
}

pub(super) fn build_fc_match_family_command(family: &str) -> Command {
    let mut command = Command::new("fc-match");
    command
        .args(["--format=%{family}\t%{file}\n", "--", family])
        .stdin(Stdio::null());
    vibex_core::process_environment::sanitize_inherited_appimage_environment(&mut command);
    command
}

/// Asks fontconfig which file backs `family`, refusing a substitution: a
/// fallback match would silently pull in a different face than requested.
fn resolved_system_font_data(family: &str) -> Option<Vec<u8>> {
    let stdout = super::run_fontconfig_stdout(
        build_fc_match_family_command(family),
        super::FONTCONFIG_FC_MATCH_MAX_STDOUT_BYTES,
    )?;

    let stdout = String::from_utf8_lossy(&stdout);
    let (matched_family, path) = stdout.lines().next()?.split_once('\t')?;
    let family_matches = matched_family
        .split(',')
        .any(|candidate| candidate.trim().eq_ignore_ascii_case(family.trim()));
    if !family_matches {
        return None;
    }

    super::read_system_font_file(Path::new(path.trim())).ok()
}

/// Checks whether a fontconfig `%{lang}` list (pipe-separated BCP-47 tags)
/// declares coverage for `prefix` (e.g. `"zh"` matches `"zh"` and `"zh-cn"`).
fn fontconfig_lang_covers(langs: &str, prefix: &str) -> bool {
    langs.split('|').any(|tag| {
        let tag = tag.trim();
        tag.eq_ignore_ascii_case(prefix)
            || tag
                .get(..prefix.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
                && tag.as_bytes().get(prefix.len()) == Some(&b'-')
    })
}

/// Parses fontconfig's `%{weight}` field, supporting both static numeric
/// weights (e.g. `"80"`, `"200"`) and variable-font ranges (e.g. `"[40 200]"`).
fn parse_fontconfig_weight_range(raw: &str) -> Option<(f32, f32)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(inner) = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        let mut parts = inner.split_whitespace();
        let min: f32 = parts.next()?.parse().ok()?;
        let max: f32 = parts.next()?.parse().ok()?;
        if parts.next().is_some() || !min.is_finite() || !max.is_finite() {
            return None;
        }
        return Some((min.min(max), min.max(max)));
    }
    let weight: f32 = trimmed.parse().ok()?;
    weight.is_finite().then_some((weight, weight))
}

fn parse_fontconfig_families(raw: &str) -> Vec<String> {
    let mut families = Vec::new();
    for entry in raw.split(',') {
        let trimmed = entry.trim();
        if !trimmed.is_empty()
            && !families
                .iter()
                .any(|existing: &String| existing.eq_ignore_ascii_case(trimmed))
        {
            families.push(trimmed.to_string());
        }
    }
    families
}

/// Returns the case-insensitive intersection of two fontconfig family alias
/// lists, preserving the order from `a`.
fn shared_family_names(a: &[String], b: &[String]) -> Vec<String> {
    let mut shared = Vec::new();
    for candidate in a {
        if b.iter().any(|other| other.eq_ignore_ascii_case(candidate))
            && !shared
                .iter()
                .any(|existing: &String| existing.eq_ignore_ascii_case(candidate))
        {
            shared.push(candidate.clone());
        }
    }
    shared
}

fn preferred_query_family(families: &[String]) -> Option<&str> {
    families
        .iter()
        .find(|name| name.is_ascii())
        .or_else(|| families.first())
        .map(String::as_str)
}

fn escape_fontconfig_family(family: &str) -> String {
    let mut escaped = String::with_capacity(family.len());
    for ch in family.chars() {
        if matches!(ch, '\\' | ':' | ',') {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped
}

struct ResolvedSystemCjkFace {
    path: PathBuf,
    families: Vec<String>,
    weight_min: f32,
    weight_max: f32,
}

impl ResolvedSystemCjkFace {
    fn is_regular(&self) -> bool {
        self.weight_min <= MAX_FONTCONFIG_REGULAR_WEIGHT
    }

    fn is_bold(&self) -> bool {
        self.weight_max >= MIN_FONTCONFIG_BOLD_WEIGHT
    }
}

struct ResolvedSystemCjkFamily {
    fonts: Vec<Vec<u8>>,
    shared_families: Vec<String>,
}

pub(super) fn build_fc_match_cjk_command(pattern: &str) -> Command {
    let mut command = Command::new("fc-match");
    command
        .args([
            "--format=%{family}\t%{weight}\t%{lang}\t%{file}\n",
            "--",
            pattern,
        ])
        .stdin(Stdio::null());
    vibex_core::process_environment::sanitize_inherited_appimage_environment(&mut command);
    command
}

/// Resolves a single system CJK face via fontconfig, rejecting entries whose
/// declared `%{lang}` set does not cover `required_lang_prefix` or whose file
/// is unreadable.
fn fc_match_cjk_face(pattern: &str, required_lang_prefix: &str) -> Option<ResolvedSystemCjkFace> {
    let stdout = super::run_fontconfig_stdout(
        build_fc_match_cjk_command(pattern),
        super::FONTCONFIG_FC_MATCH_MAX_STDOUT_BYTES,
    )?;

    let stdout = String::from_utf8_lossy(&stdout);
    let mut fields = stdout.lines().next()?.split('\t');
    let families = parse_fontconfig_families(fields.next()?);
    let (weight_min, weight_max) = parse_fontconfig_weight_range(fields.next()?)?;
    let langs = fields.next()?;
    let path = fields.next()?.trim();
    if families.is_empty()
        || path.is_empty()
        || !fontconfig_lang_covers(langs, required_lang_prefix)
    {
        return None;
    }

    let path = PathBuf::from(path);
    if !path.is_file() {
        return None;
    }

    Some(ResolvedSystemCjkFace {
        path,
        families,
        weight_min,
        weight_max,
    })
}

/// Probes the full weight ladder (`regular`, `medium`, `semibold`, `bold`) of a
/// single candidate CJK family. Succeeds only when that exact family provides
/// both a regular face (`<= 120`) and a semibold/bold face (`>= 180`), ensuring
/// normal and bold CJK fallback never mix across different families.
fn resolve_same_family_cjk_ladder(
    seed: ResolvedSystemCjkFace,
    seed_weight_pattern: &str,
    lang_tag: &str,
    required_lang_prefix: &str,
) -> Option<ResolvedSystemCjkFamily> {
    let query_family = escape_fontconfig_family(preferred_query_family(&seed.families)?);
    let seed_families = seed.families.clone();

    let mut faces = vec![seed];
    for &weight in SYSTEM_CJK_WEIGHT_PATTERNS {
        if weight == seed_weight_pattern {
            continue;
        }
        let pattern = format!("{query_family}:lang={lang_tag}:weight={weight}");
        let Some(face) = fc_match_cjk_face(&pattern, required_lang_prefix) else {
            continue;
        };
        if !shared_family_names(&seed_families, &face.families).is_empty() {
            faces.push(face);
        }
    }

    let regular_face = faces.iter().find(|face| face.is_regular())?;
    let bold_face = faces.iter().find(|face| face.is_bold())?;

    let mut shared_families = shared_family_names(&regular_face.families, &bold_face.families);
    if shared_families.is_empty() {
        shared_families = seed_families;
    }

    let mut fonts = Vec::new();
    let mut loaded_regular = false;
    let mut loaded_bold = false;
    let mut path_loaded: HashMap<PathBuf, bool> = HashMap::new();

    for face in &faces {
        let ok = if let Some(&cached) = path_loaded.get(&face.path) {
            cached
        } else {
            match super::read_system_font_file(&face.path) {
                Ok(data) => {
                    fonts.push(data);
                    path_loaded.insert(face.path.clone(), true);
                    true
                }
                Err(error) => {
                    tracing::debug!("failed to read system CJK font {:?}: {error}", face.path);
                    path_loaded.insert(face.path.clone(), false);
                    false
                }
            }
        };
        if ok {
            loaded_regular |= face.is_regular();
            loaded_bold |= face.is_bold();
        }
    }

    if !loaded_regular || !loaded_bold || fonts.is_empty() {
        return None;
    }

    Some(ResolvedSystemCjkFamily {
        fonts,
        shared_families,
    })
}

fn normalized_locale(locale: &str) -> String {
    locale
        .split(['.', '@'])
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
        .replace('_', "-")
}

fn preferred_cjk_lang_targets(locale: &str) -> &'static [(&'static str, &'static str)] {
    let normalized = normalized_locale(locale);
    if normalized.starts_with("zh-hk") || normalized.starts_with("zh-mo") {
        &[
            ("zh-hk", "zh"),
            ("zh-tw", "zh"),
            ("zh-cn", "zh"),
            ("ja", "ja"),
            ("ko", "ko"),
        ]
    } else if normalized.starts_with("zh-tw") || normalized.starts_with("zh-hant") {
        &[
            ("zh-tw", "zh"),
            ("zh-cn", "zh"),
            ("zh-hk", "zh"),
            ("ja", "ja"),
            ("ko", "ko"),
        ]
    } else if normalized.starts_with("ja") {
        &[("ja", "ja"), ("zh-cn", "zh"), ("ko", "ko")]
    } else if normalized.starts_with("ko") {
        &[("ko", "ko"), ("zh-cn", "zh"), ("ja", "ja")]
    } else {
        &[("zh-cn", "zh"), ("ja", "ja"), ("ko", "ko")]
    }
}

/// Resolves the host's locale-preferred multi-weight sans-serif CJK family via
/// fontconfig. Returns `None` if no single system CJK family offers both
/// regular and semibold/bold faces so the text system cleanly falls back to
/// bundled `WenQuanYi Micro Hei` for every weight.
fn resolved_system_cjk_family_fonts(locale: &str) -> Option<ResolvedSystemCjkFamily> {
    for &(lang_tag, prefix) in preferred_cjk_lang_targets(locale) {
        let regular_pattern = format!("sans-serif:lang={lang_tag}:weight=regular");
        let regular_seed = fc_match_cjk_face(&regular_pattern, prefix);
        let regular_families = regular_seed
            .as_ref()
            .map(|seed| seed.families.clone())
            .unwrap_or_default();

        if let Some(seed) = regular_seed
            && let Some(family) = resolve_same_family_cjk_ladder(seed, "regular", lang_tag, prefix)
        {
            return Some(family);
        }

        // If the default regular match is a single-weight CJK font (e.g.
        // WenQuanYi Micro Hei), check whether the bold match belongs to a
        // separate multi-weight CJK family that also ships a regular face.
        let bold_pattern = format!("sans-serif:lang={lang_tag}:weight=bold");
        if let Some(bold_seed) = fc_match_cjk_face(&bold_pattern, prefix)
            && bold_seed.is_bold()
            && shared_family_names(&regular_families, &bold_seed.families).is_empty()
            && let Some(family) =
                resolve_same_family_cjk_ladder(bold_seed, "bold", lang_tag, prefix)
        {
            return Some(family);
        }

        tracing::debug!(
            "fontconfig found no multi-weight same-family CJK font for lang={lang_tag:?}"
        );
    }

    None
}

fn system_locale() -> String {
    for key in ["LC_ALL", "LC_CTYPE", "LANG"] {
        if let Ok(value) = std::env::var(key) {
            let trimmed = value.trim();
            if !trimmed.is_empty() && trimmed != "C" && trimmed != "POSIX" {
                return trimmed.to_string();
            }
        }
    }
    String::new()
}

fn preferred_cjk_regional_suffixes(locale: &str) -> &'static [&'static str] {
    let normalized = normalized_locale(locale);
    if normalized.starts_with("zh-hk") || normalized.starts_with("zh-mo") {
        &["HK", "TC", "TW", "Hant", "SC", "CN", "Hans", "JP", "KR"]
    } else if normalized.starts_with("zh-tw") || normalized.starts_with("zh-hant") {
        &["TC", "TW", "Hant", "SC", "CN", "Hans", "HK", "JP", "KR"]
    } else if normalized.starts_with("ja") {
        &["JP", "SC", "CN", "Hans", "TC", "TW", "Hant", "KR", "HK"]
    } else if normalized.starts_with("ko") {
        &["KR", "SC", "CN", "Hans", "JP", "TC", "TW", "Hant", "HK"]
    } else {
        &["SC", "CN", "Hans", "TC", "TW", "Hant", "HK", "JP", "KR"]
    }
}

fn strip_cjk_regional_suffix(family: &str) -> Option<&str> {
    let trimmed = family.trim();
    for suffix in KNOWN_CJK_REGIONAL_SUFFIXES {
        if trimmed.len() > suffix.len() + 1 {
            let split_at = trimmed.len() - suffix.len();
            if trimmed.as_bytes()[split_at - 1] == b' '
                && trimmed[split_at..].eq_ignore_ascii_case(suffix)
            {
                return Some(trimmed[..split_at - 1].trim_end());
            }
        }
    }
    None
}

/// Selects the loaded family name matching `matched_families` for `locale`.
/// When a multi-script collection (TTC) exposes regional siblings sharing a
/// base prefix (e.g. `<Base> JP`, `<Base> SC`, `<Base> TC`), prefers the
/// sibling matching `locale` without hardcoding any vendor or family name.
fn select_cjk_fallback_family(
    loaded_families: &[String],
    matched_families: &[String],
    locale: &str,
) -> Option<String> {
    let suffixes = preferred_cjk_regional_suffixes(locale);
    for matched in matched_families {
        if let Some(base) = strip_cjk_regional_suffix(matched) {
            for &suffix in suffixes {
                let candidate = format!("{base} {suffix}");
                if let Some(found) = loaded_families
                    .iter()
                    .find(|family| family.eq_ignore_ascii_case(&candidate))
                {
                    return Some(found.clone());
                }
            }
        }
    }

    for matched in matched_families {
        if let Some(found) = loaded_families
            .iter()
            .find(|family| family.eq_ignore_ascii_case(matched))
        {
            return Some(found.clone());
        }
    }

    loaded_families.first().cloned()
}

fn bounded_text_system() -> BoundedTextSystem {
    let text_system = CosmicTextSystem::new_without_system_fonts(SYSTEM_FONT_FALLBACK);

    let mut fonts: Vec<Cow<'static, [u8]>> = vec![
        Cow::Borrowed(crate::assets::IBM_PLEX_SANS_REGULAR),
        Cow::Borrowed(crate::assets::IBM_PLEX_SANS_ITALIC),
        Cow::Borrowed(crate::assets::IBM_PLEX_SANS_SEMIBOLD),
        Cow::Borrowed(crate::assets::IBM_PLEX_SANS_SEMIBOLD_ITALIC),
        Cow::Borrowed(crate::assets::LILEX_REGULAR),
        Cow::Borrowed(crate::assets::LILEX_ITALIC),
        Cow::Borrowed(crate::assets::LILEX_BOLD),
        Cow::Borrowed(crate::assets::LILEX_BOLD_ITALIC),
    ];
    for family in REQUIRED_SYSTEM_FONT_FAMILIES {
        match resolved_system_font_data(family) {
            Some(data) => fonts.push(Cow::Owned(data)),
            None => {
                tracing::debug!("fontconfig could not resolve required font family {family:?}")
            }
        }
    }

    if let Err(error) = text_system.add_fonts(fonts) {
        tracing::warn!("failed to load the bounded Linux font set: {error:#}");
    }

    let locale = system_locale();
    let base_families: HashSet<String> = text_system.all_font_names().into_iter().collect();
    let (cjk_fallback_family, initial_cjk_ids) = match resolved_system_cjk_family_fonts(&locale) {
        Some(cjk_family) => {
            match text_system.add_fonts(cjk_family.fonts.into_iter().map(Cow::Owned).collect()) {
                Ok(()) => {
                    let added_families: Vec<String> = text_system
                        .all_font_names()
                        .into_iter()
                        .filter(|family| !base_families.contains(family))
                        .collect();
                    let selected = select_cjk_fallback_family(
                        &added_families,
                        &cjk_family.shared_families,
                        &locale,
                    );
                    match selected.and_then(|family| {
                        BoundedTextSystem::resolve_cjk_font_ids(&text_system, &family)
                            .map(|ids| (family, ids))
                    }) {
                        Some((family, ids)) => (Some(family), Some(ids)),
                        None => (None, None),
                    }
                }
                Err(error) => {
                    tracing::warn!("failed to load system CJK font family: {error:#}");
                    (None, None)
                }
            }
        }
        None => (None, None),
    };

    BoundedTextSystem {
        inner: text_system,
        cjk_fallback_family,
        cjk_font_ids: RwLock::new(initial_cjk_ids),
        ascii_coverage: RwLock::new(HashMap::new()),
    }
}

fn wrap_platform(inner: Rc<dyn Platform>) -> Rc<dyn Platform> {
    Rc::new(BoundedFontPlatform {
        inner,
        text_system: Arc::new(bounded_text_system()),
    })
}

/// The Linux platform with Vibex's bounded font stack installed.
pub fn platform() -> Rc<dyn Platform> {
    wrap_platform(gpui_platform::current_platform(false))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{
        A11yCallbacks, App, AppContext as _, Application, Capslock, Context, DispatchEventResult,
        Entity, GpuSpecs, InteractiveElement as _, IntoElement, ParentElement as _, PlatformAtlas,
        PlatformInput, PlatformInputHandler, Point, PromptButton, PromptLevel, Render,
        RequestFrameOptions, Scene, StatefulInteractiveElement as _, TestDispatcher, Window,
        WindowBackgroundAppearance, WindowBounds, WindowControlArea, WindowOptions,
        WindowVisibility, accesskit, div,
    };
    use raw_window_handle::{
        DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, WindowHandle,
    };
    use std::sync::{
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };

    type CapturedA11ySlot = Arc<Mutex<Option<A11yCallbacks>>>;

    struct RecordingPopupHost {
        presents: Arc<AtomicUsize>,
    }

    impl PlatformPopupHost for RecordingPopupHost {
        fn popup_room(&self, _at: Point<Pixels>) -> Option<Bounds<Pixels>> {
            Some(Bounds::new(
                Point::default(),
                Size::new(gpui::px(800.0), gpui::px(600.0)),
            ))
        }

        fn present_popup(&self, _popup: &gpui::PopupFrame, _scene: &Scene) {
            self.presents.fetch_add(1, Ordering::Relaxed);
        }

        fn hide_popup(&self, _popup: u64) {}
    }

    /// Captures the `A11yCallbacks` installed by `Window::new` and optionally
    /// exposes a recording `PlatformPopupHost` while delegating every other
    /// `PlatformWindow` method to a headless Linux window.
    struct A11yHookWindow {
        inner: Box<dyn PlatformWindow>,
        callbacks: CapturedA11ySlot,
        tree_updates: Arc<AtomicUsize>,
        popup_host: Option<RecordingPopupHost>,
    }

    impl HasWindowHandle for A11yHookWindow {
        fn window_handle(&self) -> std::result::Result<WindowHandle<'_>, HandleError> {
            self.inner.window_handle()
        }
    }

    impl HasDisplayHandle for A11yHookWindow {
        fn display_handle(&self) -> std::result::Result<DisplayHandle<'_>, HandleError> {
            self.inner.display_handle()
        }
    }

    impl PlatformWindow for A11yHookWindow {
        fn bounds(&self) -> Bounds<Pixels> {
            self.inner.bounds()
        }
        fn is_maximized(&self) -> bool {
            self.inner.is_maximized()
        }
        fn window_bounds(&self) -> WindowBounds {
            self.inner.window_bounds()
        }
        fn content_size(&self) -> Size<Pixels> {
            self.inner.content_size()
        }
        fn resize(&mut self, size: Size<Pixels>) {
            self.inner.resize(size);
        }
        fn scale_factor(&self) -> f32 {
            self.inner.scale_factor()
        }
        fn appearance(&self) -> WindowAppearance {
            self.inner.appearance()
        }
        fn display(&self) -> Option<Rc<dyn PlatformDisplay>> {
            self.inner.display()
        }
        fn mouse_position(&self) -> Point<Pixels> {
            self.inner.mouse_position()
        }
        fn modifiers(&self) -> gpui::Modifiers {
            self.inner.modifiers()
        }
        fn capslock(&self) -> Capslock {
            self.inner.capslock()
        }
        fn set_input_handler(&mut self, input_handler: PlatformInputHandler) {
            self.inner.set_input_handler(input_handler);
        }
        fn take_input_handler(&mut self) -> Option<PlatformInputHandler> {
            self.inner.take_input_handler()
        }
        fn prompt(
            &self,
            level: PromptLevel,
            msg: &str,
            detail: Option<&str>,
            answers: &[PromptButton],
        ) -> Option<oneshot::Receiver<usize>> {
            self.inner.prompt(level, msg, detail, answers)
        }
        fn activate(&self) {
            self.inner.activate();
        }
        fn is_active(&self) -> bool {
            self.inner.is_active()
        }
        fn visibility(&self) -> WindowVisibility {
            self.inner.visibility()
        }
        fn is_hovered(&self) -> bool {
            self.inner.is_hovered()
        }
        fn background_appearance(&self) -> WindowBackgroundAppearance {
            self.inner.background_appearance()
        }
        fn set_title(&mut self, title: &str) {
            self.inner.set_title(title);
        }
        fn set_background_appearance(&self, background_appearance: WindowBackgroundAppearance) {
            self.inner.set_background_appearance(background_appearance);
        }
        fn minimize(&self) {
            self.inner.minimize();
        }
        fn zoom(&self) {
            self.inner.zoom();
        }
        fn toggle_fullscreen(&self) {
            self.inner.toggle_fullscreen();
        }
        fn is_fullscreen(&self) -> bool {
            self.inner.is_fullscreen()
        }
        fn on_request_frame(&self, callback: Box<dyn FnMut(RequestFrameOptions)>) {
            self.inner.on_request_frame(callback);
        }
        fn on_input(&self, callback: Box<dyn FnMut(PlatformInput) -> DispatchEventResult>) {
            self.inner.on_input(callback);
        }
        fn on_active_status_change(&self, callback: Box<dyn FnMut(bool)>) {
            self.inner.on_active_status_change(callback);
        }
        fn on_visibility_change(&self, callback: Box<dyn FnMut(WindowVisibility)>) {
            self.inner.on_visibility_change(callback);
        }
        fn on_hover_status_change(&self, callback: Box<dyn FnMut(bool)>) {
            self.inner.on_hover_status_change(callback);
        }
        fn on_resize(&self, callback: Box<dyn FnMut(Size<Pixels>, f32)>) {
            self.inner.on_resize(callback);
        }
        fn on_moved(&self, callback: Box<dyn FnMut()>) {
            self.inner.on_moved(callback);
        }
        fn on_display_changed(&self, callback: Box<dyn FnMut()>) {
            self.inner.on_display_changed(callback);
        }
        fn on_should_close(&self, callback: Box<dyn FnMut() -> bool>) {
            self.inner.on_should_close(callback);
        }
        fn on_hit_test_window_control(
            &self,
            callback: Box<dyn FnMut() -> Option<WindowControlArea>>,
        ) {
            self.inner.on_hit_test_window_control(callback);
        }
        fn on_close(&self, callback: Box<dyn FnOnce()>) {
            self.inner.on_close(callback);
        }
        fn on_appearance_changed(&self, callback: Box<dyn FnMut()>) {
            self.inner.on_appearance_changed(callback);
        }
        fn draw(&self, scene: &Scene) {
            self.inner.draw(scene);
        }
        fn popup_host(&self) -> Option<&dyn PlatformPopupHost> {
            self.popup_host
                .as_ref()
                .map(|host| host as &dyn PlatformPopupHost)
        }
        fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
            self.inner.sprite_atlas()
        }
        fn is_subpixel_rendering_supported(&self) -> bool {
            self.inner.is_subpixel_rendering_supported()
        }
        fn gpu_specs(&self) -> Option<GpuSpecs> {
            self.inner.gpu_specs()
        }
        fn update_ime_position(&self, bounds: Bounds<Pixels>) {
            self.inner.update_ime_position(bounds);
        }
        fn a11y_init(&self, callbacks: A11yCallbacks) {
            *self.callbacks.lock().unwrap() = Some(callbacks);
        }
        fn a11y_tree_update(&self, _tree_update: accesskit::TreeUpdate) {
            self.tree_updates.fetch_add(1, Ordering::Relaxed);
        }
    }

    struct A11yHookPlatform {
        inner: Rc<dyn Platform>,
        dispatcher: Arc<TestDispatcher>,
        callbacks: CapturedA11ySlot,
        tree_updates: Arc<AtomicUsize>,
        popup_presents: Option<Arc<AtomicUsize>>,
    }

    impl Platform for A11yHookPlatform {
        fn platform_info(&self) -> PlatformInfo {
            self.inner.platform_info()
        }
        fn foreground_executor(&self) -> ForegroundExecutor {
            ForegroundExecutor::new(self.dispatcher.clone())
        }
        fn text_system(&self) -> Arc<dyn PlatformTextSystem> {
            self.inner.text_system()
        }
        fn run(&self, on_finish_launching: Box<dyn 'static + FnOnce()>) {
            // Run synchronously without entering the Linux event loop so tests
            // control frame timing and foreground task draining explicitly.
            on_finish_launching();
            self.dispatcher.run_until_parked();
        }
        fn quit(&self) {
            self.inner.quit()
        }
        fn restart(&self, binary_path: Option<PathBuf>, arguments: Vec<std::ffi::OsString>) {
            self.inner.restart(binary_path, arguments)
        }
        fn activate(&self, ignoring_other_apps: bool) {
            self.inner.activate(ignoring_other_apps)
        }
        fn hide(&self) {
            self.inner.hide()
        }
        fn hide_other_apps(&self) {
            self.inner.hide_other_apps()
        }
        fn unhide_other_apps(&self) {
            self.inner.unhide_other_apps()
        }
        fn displays(&self) -> Vec<Rc<dyn PlatformDisplay>> {
            self.inner.displays()
        }
        fn primary_display(&self) -> Option<Rc<dyn PlatformDisplay>> {
            self.inner.primary_display()
        }
        fn on_displays_changed(&self, callback: Box<dyn FnMut()>) {
            self.inner.on_displays_changed(callback)
        }
        fn active_window(&self) -> Option<AnyWindowHandle> {
            self.inner.active_window()
        }
        fn open_window(
            &self,
            handle: AnyWindowHandle,
            options: WindowParams,
        ) -> anyhow::Result<Box<dyn PlatformWindow>> {
            let window = self.inner.open_window(handle, options)?;
            let wrapped = A11yHookWindow {
                inner: window,
                callbacks: self.callbacks.clone(),
                tree_updates: self.tree_updates.clone(),
                popup_host: self
                    .popup_presents
                    .as_ref()
                    .map(|presents| RecordingPopupHost {
                        presents: presents.clone(),
                    }),
            };
            if self.popup_presents.is_some() {
                assert!(wrapped.popup_host().is_some());
            }
            Ok(Box::new(wrapped))
        }
        fn window_appearance(&self) -> WindowAppearance {
            self.inner.window_appearance()
        }
        fn open_url(&self, url: &str) {
            self.inner.open_url(url)
        }
        fn on_open_urls(&self, callback: Box<dyn FnMut(Vec<String>)>) {
            self.inner.on_open_urls(callback)
        }
        fn register_url_scheme(&self, url: &str) -> Task<Result<()>> {
            self.inner.register_url_scheme(url)
        }
        fn prompt_for_paths(
            &self,
            options: PathPromptOptions,
        ) -> oneshot::Receiver<Result<Option<Vec<PathBuf>>>> {
            self.inner.prompt_for_paths(options)
        }
        fn prompt_for_new_path(
            &self,
            directory: &Path,
            suggested_name: Option<&str>,
        ) -> oneshot::Receiver<Result<Option<PathBuf>>> {
            self.inner.prompt_for_new_path(directory, suggested_name)
        }
        fn can_select_mixed_files_and_dirs(&self) -> bool {
            self.inner.can_select_mixed_files_and_dirs()
        }
        fn reveal_path(&self, path: &Path) {
            self.inner.reveal_path(path)
        }
        fn open_with_system(&self, path: &Path) {
            self.inner.open_with_system(path)
        }
        fn on_quit(&self, callback: Box<dyn FnMut() -> bool>) {
            self.inner.on_quit(callback)
        }
        fn on_reopen(&self, callback: Box<dyn FnMut()>) {
            self.inner.on_reopen(callback)
        }
        fn on_system_sleep(&self, callback: Box<dyn FnMut()>) {
            self.inner.on_system_sleep(callback)
        }
        fn on_system_wake(&self, callback: Box<dyn FnMut()>) {
            self.inner.on_system_wake(callback)
        }
        fn set_menus(&self, menus: Vec<Menu>, keymap: &Keymap) {
            self.inner.set_menus(menus, keymap)
        }
        fn set_dock_menu(&self, menu: Vec<MenuItem>, keymap: &Keymap) {
            self.inner.set_dock_menu(menu, keymap)
        }
        fn on_app_menu_action(&self, callback: Box<dyn FnMut(&dyn Action)>) {
            self.inner.on_app_menu_action(callback)
        }
        fn on_will_open_app_menu(&self, callback: Box<dyn FnMut()>) {
            self.inner.on_will_open_app_menu(callback)
        }
        fn on_validate_app_menu_command(&self, callback: Box<dyn FnMut(&dyn Action) -> bool>) {
            self.inner.on_validate_app_menu_command(callback)
        }
        fn thermal_state(&self) -> ThermalState {
            self.inner.thermal_state()
        }
        fn on_thermal_state_change(&self, callback: Box<dyn FnMut()>) {
            self.inner.on_thermal_state_change(callback)
        }
        fn prevent_idle_sleep(&self, reason: &str) -> Task<Result<ActivityGuard>> {
            self.inner.prevent_idle_sleep(reason)
        }
        fn app_path(&self) -> Result<PathBuf> {
            self.inner.app_path()
        }
        fn path_for_auxiliary_executable(&self, name: &str) -> Result<PathBuf> {
            self.inner.path_for_auxiliary_executable(name)
        }
        fn set_cursor_style(&self, style: CursorStyle) {
            self.inner.set_cursor_style(style)
        }
        fn hide_cursor_until_mouse_moves(&self) {
            self.inner.hide_cursor_until_mouse_moves()
        }
        fn is_cursor_visible(&self) -> bool {
            self.inner.is_cursor_visible()
        }
        fn should_auto_hide_scrollbars(&self) -> bool {
            self.inner.should_auto_hide_scrollbars()
        }
        fn read_from_clipboard(&self) -> Option<ClipboardItem> {
            self.inner.read_from_clipboard()
        }
        fn write_to_clipboard(&self, item: ClipboardItem) {
            self.inner.write_to_clipboard(item)
        }
        fn read_from_primary(&self) -> Option<ClipboardItem> {
            self.inner.read_from_primary()
        }
        fn write_to_primary(&self, item: ClipboardItem) {
            self.inner.write_to_primary(item)
        }
        fn write_credentials(
            &self,
            url: &str,
            username: &str,
            password: &[u8],
        ) -> Task<Result<()>> {
            self.inner.write_credentials(url, username, password)
        }
        fn read_credentials(&self, url: &str) -> Task<Result<Option<(String, Vec<u8>)>>> {
            self.inner.read_credentials(url)
        }
        fn delete_credentials(&self, url: &str) -> Task<Result<()>> {
            self.inner.delete_credentials(url)
        }
        fn keyboard_layout(&self) -> Box<dyn PlatformKeyboardLayout> {
            self.inner.keyboard_layout()
        }
        fn keyboard_mapper(&self) -> Rc<dyn PlatformKeyboardMapper> {
            self.inner.keyboard_mapper()
        }
        fn on_keyboard_layout_change(&self, callback: Box<dyn FnMut()>) {
            self.inner.on_keyboard_layout_change(callback)
        }
    }

    struct RetainedChildView;

    impl Render for RetainedChildView {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .id("retained-child")
                .role(gpui::Role::Label)
                .aria_label("Retained accessibility label")
                .child("Retained text")
                .child(gpui::canvas(
                    |_bounds, window, _cx| {
                        let style = window.text_style();
                        let run = gpui::TextRun {
                            len: "Prepaint text".len(),
                            font: style.font(),
                            color: style.color,
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        };
                        let _ = window.text_system().shape_line(
                            "Prepaint text".into(),
                            gpui::px(14.0),
                            &[run],
                            None,
                        );
                    },
                    |_, (), _, _| {},
                ))
        }
    }

    struct RetainedRootView {
        tick: usize,
        child: Entity<RetainedChildView>,
    }

    impl Render for RetainedRootView {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .id("retained-root")
                .child(format!("tick {}", self.tick))
                .child(self.child.clone())
        }
    }

    fn draw_frame(cx: &mut App, window: AnyWindowHandle) {
        cx.update_window(window, |_, window, cx| {
            window.draw(cx).clear(cx);
        })
        .expect("draw frame");
    }

    fn run_a11y_harness(
        body: impl FnOnce(
            &mut App,
            AnyWindowHandle,
            Entity<RetainedRootView>,
            CapturedA11ySlot,
            Arc<AtomicUsize>,
        ) + 'static,
    ) {
        let callbacks: CapturedA11ySlot = Arc::new(Mutex::new(None));
        let tree_updates = Arc::new(AtomicUsize::new(0));
        let dispatcher = Arc::new(TestDispatcher::new(0));
        let ran = Arc::new(AtomicBool::new(false));
        let ran_in_task = ran.clone();
        let hook_platform: Rc<dyn Platform> = Rc::new(A11yHookPlatform {
            inner: gpui_platform::current_platform(true),
            dispatcher,
            callbacks: callbacks.clone(),
            tree_updates: tree_updates.clone(),
            popup_presents: None,
        });
        let platform = wrap_platform(hook_platform);

        Application::with_platform(platform).run(move |cx| {
            let open_task = cx.open_window(WindowOptions::default(), |_, cx| {
                let child = cx.new(|_| RetainedChildView);
                cx.new(|_| RetainedRootView { tick: 0, child })
            });
            cx.spawn(async move |cx| {
                let window = open_task.await.expect("open headless window");
                cx.update(|cx| {
                    let root = window.entity(cx).expect("root entity");
                    body(cx, window.into(), root, callbacks, tree_updates);
                    ran_in_task.store(true, Ordering::Release);
                });
            })
            .detach();
        });
        assert!(ran.load(Ordering::Acquire), "a11y harness body did not run");
    }

    #[test]
    fn a11y_deactivation_before_refresh_does_not_panic_reused_prepaint() {
        run_a11y_harness(|cx, window, root, callbacks, tree_updates| {
            // Activate accessibility and draw a frame so `RetainedChildView`
            // caches a prepaint range with non-empty `fast_a11y_index`.
            {
                let guard = callbacks.lock().unwrap();
                let cb = guard.as_ref().expect("a11y callbacks installed");
                assert!((cb.activation)().is_some());
            }
            draw_frame(cx, window);
            let updates_after_active_frame = tree_updates.load(Ordering::Relaxed);
            assert!(
                updates_after_active_frame > 0,
                "expected a11y tree update while accessibility is active"
            );

            // Simulate `accesskit_unix` calling deactivation on its background
            // thread before the foreground executor has run `window.refresh()`.
            {
                let guard = callbacks.lock().unwrap();
                let cb = guard.as_ref().expect("a11y callbacks installed");
                (cb.deactivation)();
            }

            // Dirty only the root; `gpui-fast` must invalidate retained prepaint
            // ranges when accessibility deactivates before refresh.
            cx.update_entity(&root, |root, cx| {
                root.tick += 1;
                cx.notify();
            });
            draw_frame(cx, window);
            assert_eq!(
                tree_updates.load(Ordering::Relaxed),
                updates_after_active_frame,
                "accessibility should be deactivated on the refreshed frame"
            );

            // Subsequent frames stay stable without panicking or emitting updates.
            cx.update_entity(&root, |root, cx| {
                root.tick += 1;
                cx.notify();
            });
            draw_frame(cx, window);
            assert_eq!(
                tree_updates.load(Ordering::Relaxed),
                updates_after_active_frame
            );
        });
    }

    #[test]
    fn a11y_reactivation_cancels_pending_deactivation() {
        run_a11y_harness(|cx, window, root, callbacks, tree_updates| {
            {
                let guard = callbacks.lock().unwrap();
                let cb = guard.as_ref().expect("a11y callbacks installed");
                assert!((cb.activation)().is_some());
            }
            draw_frame(cx, window);
            let before = tree_updates.load(Ordering::Relaxed);
            assert!(before > 0);

            // Deactivate then immediately re-activate before the next draw.
            {
                let guard = callbacks.lock().unwrap();
                let cb = guard.as_ref().expect("a11y callbacks installed");
                (cb.deactivation)();
                assert!((cb.activation)().is_some());
            }

            cx.update_entity(&root, |root, cx| {
                root.tick += 1;
                cx.notify();
            });
            draw_frame(cx, window);
            assert!(
                tree_updates.load(Ordering::Relaxed) > before,
                "re-activation before draw must keep accessibility active"
            );
        });
    }

    #[test]
    fn add_fonts_without_refresh_windows_does_not_panic_reused_prepaint() {
        run_a11y_harness(|cx, window, root, _callbacks, _tree_updates| {
            // First frame caches `RetainedChildView`'s line layout range at the
            // initial font generation.
            draw_frame(cx, window);

            // Load a font directly through `TextSystem::add_fonts` without
            // calling `cx.refresh_windows()`.
            cx.text_system()
                .add_fonts(vec![Cow::Borrowed(crate::assets::IBM_PLEX_SANS_REGULAR)])
                .expect("add bundled font");

            // Dirty only the root; `gpui-fast` must invalidate retained line
            // layout ranges when the font generation advances.
            cx.update_entity(&root, |root, cx| {
                root.tick += 1;
                cx.notify();
            });
            draw_frame(cx, window);
        });
    }

    struct BeyondWindowPopupView;

    impl Render for BeyondWindowPopupView {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div().child(gpui::deferred(div().child("Popover content")).beyond_window())
        }
    }

    #[test]
    fn in_window_popup_window_suppresses_platform_popup_host() {
        let presents = Arc::new(AtomicUsize::new(0));
        let dispatcher = Arc::new(TestDispatcher::new(0));
        let ran = Arc::new(AtomicBool::new(false));
        let ran_in_task = ran.clone();

        let hook_platform: Rc<dyn Platform> = Rc::new(A11yHookPlatform {
            inner: gpui_platform::current_platform(true),
            dispatcher,
            callbacks: Arc::new(Mutex::new(None)),
            tree_updates: Arc::new(AtomicUsize::new(0)),
            popup_presents: Some(presents.clone()),
        });
        let platform = wrap_platform(hook_platform);

        Application::with_platform(platform).run(move |cx| {
            let open_task = cx.open_window(WindowOptions::default(), |_, cx| {
                cx.new(|_| BeyondWindowPopupView)
            });
            cx.spawn(async move |cx| {
                let window = open_task.await.expect("open headless window");
                cx.update(|cx| {
                    draw_frame(cx, window.into());
                    ran_in_task.store(true, Ordering::Release);
                });
            })
            .detach();
        });

        assert!(
            ran.load(Ordering::Acquire),
            "popup host test body did not run"
        );
        assert_eq!(
            presents.load(Ordering::Relaxed),
            0,
            "BoundedFontPlatform must keep beyond_window popups in-window instead of invoking PlatformPopupHost"
        );
    }

    #[test]
    fn fontconfig_lang_prefix_matching() {
        assert!(fontconfig_lang_covers("en|zh-cn|ja|ko", "zh"));
        assert!(fontconfig_lang_covers("en|ZH-TW", "zh"));
        assert!(fontconfig_lang_covers("ja|en", "ja"));
        assert!(!fontconfig_lang_covers("en|de|fr", "zh"));
        assert!(!fontconfig_lang_covers("zho|en", "zh"));
    }

    #[test]
    fn fontconfig_weight_range_and_shared_family_parsing() {
        assert_eq!(parse_fontconfig_weight_range("80"), Some((80.0, 80.0)));
        assert_eq!(parse_fontconfig_weight_range("200"), Some((200.0, 200.0)));
        assert_eq!(
            parse_fontconfig_weight_range("[40 200]"),
            Some((40.0, 200.0))
        );
        assert_eq!(parse_fontconfig_weight_range(""), None);
        assert_eq!(parse_fontconfig_weight_range("[40 100 200]"), None);
        assert_eq!(parse_fontconfig_weight_range("NaN"), None);

        let regular = parse_fontconfig_families("苹方-简,PingFang SC,蘋方-簡");
        let semibold = parse_fontconfig_families(
            "苹方-简,PingFang SC,蘋方-簡,PingFang SC Semibold,苹方-简 中粗体",
        );
        let shared = shared_family_names(&regular, &semibold);
        assert_eq!(shared, vec!["苹方-简", "PingFang SC", "蘋方-簡"]);
        assert_eq!(preferred_query_family(&shared), Some("PingFang SC"));
    }

    #[test]
    fn font_id_tagging_preserves_weight_bucket_and_italic_style() {
        assert_eq!(
            CjkWeightBucket::from_font_weight(FontWeight::LIGHT),
            CjkWeightBucket::Normal
        );
        assert_eq!(
            CjkWeightBucket::from_font_weight(FontWeight::NORMAL),
            CjkWeightBucket::Normal
        );
        assert_eq!(
            CjkWeightBucket::from_font_weight(FontWeight::MEDIUM),
            CjkWeightBucket::Medium
        );
        assert_eq!(
            CjkWeightBucket::from_font_weight(FontWeight::SEMIBOLD),
            CjkWeightBucket::SemiBold
        );
        assert_eq!(
            CjkWeightBucket::from_font_weight(FontWeight::BOLD),
            CjkWeightBucket::Bold
        );
        assert_eq!(
            CjkWeightBucket::from_font_weight(FontWeight::BLACK),
            CjkWeightBucket::Bold
        );

        let base = FontId(42);
        for bucket in [
            CjkWeightBucket::Normal,
            CjkWeightBucket::Medium,
            CjkWeightBucket::SemiBold,
            CjkWeightBucket::Bold,
        ] {
            for italic in [false, true] {
                let tagged = BoundedTextSystem::tag_font_id(base, bucket, italic);
                assert!(BoundedTextSystem::is_cjk_tagged(tagged));
                assert_eq!(BoundedTextSystem::untag_font_id(tagged), base);
                assert_eq!(BoundedTextSystem::cjk_weight_bucket(tagged), bucket);
                assert_eq!(BoundedTextSystem::is_italic_tagged(tagged), italic);
                assert_eq!(
                    tagged.0 >> 31,
                    0,
                    "tag bits must remain inside the lower 31 bits"
                );
            }
        }
    }

    #[test]
    fn locale_selects_expected_cjk_fallback_family() {
        let noto_ttc: Vec<String> = [
            "Noto Sans CJK JP",
            "Noto Sans CJK KR",
            "Noto Sans CJK SC",
            "Noto Sans CJK TC",
            "Noto Sans CJK HK",
            "Noto Sans Mono CJK SC",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let matched = vec!["Noto Sans CJK KR".to_string()];

        assert_eq!(
            select_cjk_fallback_family(&noto_ttc, &matched, "zh_CN.UTF-8").as_deref(),
            Some("Noto Sans CJK SC")
        );
        assert_eq!(
            select_cjk_fallback_family(&noto_ttc, &matched, "zh_TW.UTF-8").as_deref(),
            Some("Noto Sans CJK TC")
        );
        assert_eq!(
            select_cjk_fallback_family(&noto_ttc, &matched, "zh_HK.UTF-8").as_deref(),
            Some("Noto Sans CJK HK")
        );
        assert_eq!(
            select_cjk_fallback_family(&noto_ttc, &matched, "ja_JP.UTF-8").as_deref(),
            Some("Noto Sans CJK JP")
        );
        assert_eq!(
            select_cjk_fallback_family(&noto_ttc, &matched, "ko_KR.UTF-8").as_deref(),
            Some("Noto Sans CJK KR")
        );
        assert_eq!(
            select_cjk_fallback_family(&noto_ttc, &matched, "").as_deref(),
            Some("Noto Sans CJK SC")
        );

        // Multi-region collection with different vendor naming (no hardcoded names).
        let source_han_loaded = vec![
            "Source Han Sans JP".to_string(),
            "Source Han Sans CN".to_string(),
            "Source Han Sans TW".to_string(),
        ];
        let source_han_matched = vec!["Source Han Sans JP".to_string()];
        assert_eq!(
            select_cjk_fallback_family(&source_han_loaded, &source_han_matched, "zh_CN.UTF-8")
                .as_deref(),
            Some("Source Han Sans CN")
        );
        assert_eq!(
            select_cjk_fallback_family(&source_han_loaded, &source_han_matched, "zh_TW.UTF-8")
                .as_deref(),
            Some("Source Han Sans TW")
        );

        // Single-region families without sibling collections resolve directly.
        let single_region_loaded = vec!["MiSans".to_string()];
        let single_region_matched = vec!["MiSans".to_string()];
        assert_eq!(
            select_cjk_fallback_family(
                &single_region_loaded,
                &single_region_matched,
                "zh_CN.UTF-8"
            )
            .as_deref(),
            Some("MiSans")
        );
    }

    #[test]
    fn cjk_fallback_pairs_all_weights_in_one_family_when_multi_weight_system_cjk_exists() {
        let locale = system_locale();
        if resolved_system_cjk_family_fonts(&locale).is_none() {
            return;
        }

        let text_system = bounded_text_system();
        // Mirror `assets::load_fonts`: adding the single-weight bundled WQY
        // fallback must NOT split normal CJK away from the paired multi-weight
        // system CJK family.
        text_system
            .add_fonts(vec![Cow::Borrowed(crate::assets::WQY_MICROHEI)])
            .expect("add WQY fallback");

        let mut families: Vec<&str> = vec![
            crate::theme::SYSTEM_UI_FONT_FAMILY,
            "sans-serif",
            crate::assets::BUNDLED_CODE_FAMILY,
        ];
        if text_system
            .all_font_names()
            .iter()
            .any(|name| name.eq_ignore_ascii_case("DejaVu Sans"))
        {
            families.push("DejaVu Sans");
        }
        if let Some(sf_pro) = resolved_system_font_data("SF Pro Display") {
            text_system
                .add_fonts(vec![Cow::Owned(sf_pro)])
                .expect("add SF Pro Display");
            families.push("SF Pro Display");
        }

        let wqy_id = text_system
            .inner
            .font_id(&gpui::font("WenQuanYi Micro Hei"))
            .expect("WQY font id");
        let normal_cjk_id = text_system
            .cjk_font_id(CjkWeightBucket::Normal, false)
            .expect("system normal CJK font id");
        let medium_cjk_id = text_system
            .cjk_font_id(CjkWeightBucket::Medium, false)
            .expect("system medium CJK font id");
        let semibold_cjk_id = text_system
            .cjk_font_id(CjkWeightBucket::SemiBold, false)
            .expect("system semibold CJK font id");
        let bold_cjk_id = text_system
            .cjk_font_id(CjkWeightBucket::Bold, false)
            .expect("system bold CJK font id");

        assert_ne!(
            normal_cjk_id, wqy_id,
            "when a multi-weight system CJK family is installed, normal CJK must pair with it instead of WQY"
        );
        assert_ne!(
            normal_cjk_id, semibold_cjk_id,
            "semibold CJK face should be heavier than normal in the paired system family"
        );
        assert_ne!(
            normal_cjk_id, bold_cjk_id,
            "bold CJK face should be heavier than normal in the paired system family"
        );

        // Pairing all weights within the same system CJK family keeps line box
        // metrics identical across unselected (Normal) and selected (SemiBold)
        // states so CJK titles do not jump or grow vertically.
        let normal_metrics = text_system.font_metrics(normal_cjk_id);
        for (label, id) in [
            ("medium", medium_cjk_id),
            ("semibold", semibold_cjk_id),
            ("bold", bold_cjk_id),
        ] {
            let metrics = text_system.font_metrics(id);
            assert_eq!(
                metrics.units_per_em, normal_metrics.units_per_em,
                "{label} CJK face must share units_per_em with normal"
            );
            assert!(
                (metrics.ascent - normal_metrics.ascent).abs() < 1e-3,
                "{label} CJK ascent ({}) diverged from normal ({})",
                metrics.ascent,
                normal_metrics.ascent
            );
            assert!(
                (metrics.descent - normal_metrics.descent).abs() < 1e-3,
                "{label} CJK descent ({}) diverged from normal ({})",
                metrics.descent,
                normal_metrics.descent
            );
        }

        let sample = "默认分支";
        let mixed = "SF Pro 默认分支";
        let weight_cases = [
            ("normal", FontWeight::NORMAL, normal_cjk_id),
            ("medium", FontWeight::MEDIUM, medium_cjk_id),
            ("semibold", FontWeight::SEMIBOLD, semibold_cjk_id),
            ("bold", FontWeight::BOLD, bold_cjk_id),
        ];

        for family in families {
            for (label, weight, expected_cjk_id) in weight_cases {
                let mut font = gpui::font(family);
                font.weight = weight;
                let font_id = text_system
                    .font_id(&font)
                    .unwrap_or_else(|err| panic!("{label} font id for {family:?}: {err:#}"));

                let cjk_layout = text_system.layout_line(
                    sample,
                    gpui::px(14.0),
                    &[FontRun {
                        len: sample.len(),
                        font_id,
                    }],
                );
                assert_eq!(
                    cjk_layout.runs[0].font_id, expected_cjk_id,
                    "family {family:?} ({label}): CJK run should route to the paired system CJK weight bucket"
                );

                let mixed_layout = text_system.layout_line(
                    mixed,
                    gpui::px(14.0),
                    &[FontRun {
                        len: mixed.len(),
                        font_id,
                    }],
                );
                assert_eq!(
                    mixed_layout.runs[0].font_id,
                    BoundedTextSystem::untag_font_id(font_id),
                    "family {family:?} ({label}): Latin prefix must stay on the user's selected family"
                );
                assert_eq!(
                    mixed_layout.runs.last().expect("cjk run").font_id,
                    expected_cjk_id,
                    "family {family:?} ({label}): CJK suffix must route to the paired system CJK weight bucket"
                );
            }
        }
    }

    #[test]
    fn without_multi_weight_system_cjk_all_weights_fall_back_uniformly_to_bundled_wqy() {
        let inner = CosmicTextSystem::new_without_system_fonts(SYSTEM_FONT_FALLBACK);
        inner
            .add_fonts(vec![
                Cow::Borrowed(crate::assets::IBM_PLEX_SANS_REGULAR),
                Cow::Borrowed(crate::assets::IBM_PLEX_SANS_SEMIBOLD),
                Cow::Borrowed(crate::assets::WQY_MICROHEI),
            ])
            .expect("add bundled fonts");

        let text_system = BoundedTextSystem {
            inner,
            cjk_fallback_family: None,
            cjk_font_ids: RwLock::new(None),
            ascii_coverage: RwLock::new(HashMap::new()),
        };

        let wqy_id = text_system
            .inner
            .font_id(&gpui::font("WenQuanYi Micro Hei"))
            .expect("WQY font id");

        let sample = "默认分支";
        for weight in [
            FontWeight::NORMAL,
            FontWeight::MEDIUM,
            FontWeight::SEMIBOLD,
            FontWeight::BOLD,
        ] {
            let mut font = gpui::font("sans-serif");
            font.weight = weight;
            let font_id = text_system.font_id(&font).expect("font id");
            let layout = text_system.layout_line(
                sample,
                gpui::px(14.0),
                &[FontRun {
                    len: sample.len(),
                    font_id,
                }],
            );
            assert_eq!(
                layout.runs[0].font_id, wqy_id,
                "without a multi-weight system CJK family, weight {weight:?} must stay uniformly on bundled WQY"
            );
        }
    }
}
