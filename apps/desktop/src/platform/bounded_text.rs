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
use std::collections::HashSet;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr::NonNull;
use std::rc::Rc;
use std::sync::{Arc, RwLock};

use anyhow::Result;
use futures_channel::oneshot;
use gpui::{
    A11yCallbacks, Action, ActivationPolicy, ActivityGuard, AnyWindowHandle, AppLifecyclePhase,
    BackgroundExecutor, Bounds, Capslock, ClipboardItem, ClipboardReadError, ComposedScene,
    Corners, CursorStyle, Decorations, DevicePixels, DispatchEventResult, ExternalDragPayload,
    Font, FontFallbacks, FontId, FontMetrics, FontRun, FontStyle, FontWeight, ForegroundExecutor,
    GlyphId, GpuSpecs, GraphicalEnvironment, Hsla, KeyDownEvent, KeybindingKeystroke, Keymap,
    LineLayout, Menu, MenuItem, MissingGlyphSink, NativeViewId, OwnedMenu, PathPromptOptions,
    Pixels, Platform, PlatformAtlas, PlatformCompositionSurface, PlatformDisplay, PlatformGestures,
    PlatformInfo, PlatformInput, PlatformInputHandler, PlatformKeyboardLayout,
    PlatformKeyboardMapper, PlatformPopupHost, PlatformSurfaceAttachment, PlatformTextSystem,
    PlatformWindow, Point, PowerMode, PromptButton, PromptLevel, RenderGlyphParams,
    RequestFrameOptions, ResizeEdge, Scene, ScreenCaptureSource, Size, SystemNotification,
    SystemNotificationResponse, SystemWindowTab, Task, TextInputConfiguration,
    TextInputStateChange, TextRenderingMode, ThermalState, WindowAppearance,
    WindowBackgroundAppearance, WindowBounds, WindowButtonLayout, WindowControlArea,
    WindowControls, WindowDecorations, WindowInsets, WindowParams, WindowVisibility,
    WindowingRequest, accesskit, layer_shell,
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
/// Minimum fontconfig weight value accepted as a bold/semibold system CJK face
/// (`FC_WEIGHT_DEMIBOLD = 180`, `FC_WEIGHT_BOLD = 200`; regular is `80`).
///
/// We intentionally load only bold system CJK faces so regular CJK text stays
/// on the bundled `WenQuanYi Micro Hei` fallback instead of changing the entire
/// UI's normal font appearance (or pulling in Japanese glyph variants when the
/// user's chosen Latin font has weight 500 like `SF Pro Display Medium`).
const MIN_FONTCONFIG_BOLD_WEIGHT: f32 = 180.0;
/// `(fontconfig lang query, required lang prefix)` pairs covering Simplified /
/// Traditional Chinese, Japanese, and Korean. Most Linux installs ship Noto
/// Sans CJK TTCs that cover all three in one file, so once a match reports
/// coverage for `ja` / `ko` we skip redundant `fc-match` calls.
const SYSTEM_CJK_LANG_TARGETS: &[(&str, &str)] = &[("zh-cn", "zh"), ("ja", "ja"), ("ko", "ko")];
/// Bit tag on `FontId` (within the lower 32 bits so `gpui-fast`'s
/// `(font_id.0 as u64) << 32` glyph cache key never truncates it) marking a
/// bold/semibold request whose missing glyphs should route to the system bold
/// CJK face in [`BoundedTextSystem::layout_line`].
const BOLD_CJK_FALLBACK_BIT: usize = 1 << 30;
/// Companion italic tag for [`BOLD_CJK_FALLBACK_BIT`] so bold-italic CJK runs
/// keep slanted synthesis.
const BOLD_CJK_ITALIC_BIT: usize = 1 << 29;
const FONT_ID_TAG_MASK: usize = BOLD_CJK_FALLBACK_BIT | BOLD_CJK_ITALIC_BIT;

/// The bundled monospace family, for callers outside this module that have to
/// agree with the `monospace` alias this wrapper resolves.
pub fn bundled_code_family() -> &'static str {
    BUNDLED_CODE_FAMILY
}

/// Wraps the platform's text system so the font database stays bounded, the
/// generic family names resolve to bundled families, and bold/semibold CJK runs
/// stay bold even when the user's primary Latin font only ships a single weight
/// (such as `SF Pro Display Medium`).
struct BoundedTextSystem {
    inner: CosmicTextSystem,
    /// Locale-matched bold system CJK family (e.g. `"Noto Sans CJK SC"`), if
    /// installed on the host.
    bold_cjk_family: Option<String>,
    /// Cached `(normal_style, italic_style)` bold CJK `FontId`s in `inner`,
    /// cleared whenever `add_fonts` invalidates `CosmicTextSystem`'s caches.
    bold_cjk_font_ids: RwLock<Option<(FontId, FontId)>>,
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
    fn untag_font_id(font_id: FontId) -> FontId {
        FontId(font_id.0 & !FONT_ID_TAG_MASK)
    }

    #[inline]
    fn is_bold_cjk_tagged(font_id: FontId) -> bool {
        font_id.0 & BOLD_CJK_FALLBACK_BIT != 0
    }

    #[inline]
    fn is_italic_tagged(font_id: FontId) -> bool {
        font_id.0 & BOLD_CJK_ITALIC_BIT != 0
    }

    fn untag_render_params(params: &RenderGlyphParams) -> RenderGlyphParams {
        let mut untagged = params.clone();
        untagged.font_id = Self::untag_font_id(params.font_id);
        untagged
    }

    fn bold_cjk_font_id(&self, italic: bool) -> Option<FontId> {
        let family = self.bold_cjk_family.as_deref()?;
        if let Some((normal_id, italic_id)) = *self
            .bold_cjk_font_ids
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
        {
            return Some(if italic { italic_id } else { normal_id });
        }

        let mut bold_font = gpui::font(family);
        bold_font.weight = FontWeight::BOLD;
        let normal_id = self.inner.font_id(&bold_font).ok()?;
        let mut bold_italic_font = bold_font;
        bold_italic_font.style = FontStyle::Italic;
        let italic_id = self.inner.font_id(&bold_italic_font).unwrap_or(normal_id);
        *self
            .bold_cjk_font_ids
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some((normal_id, italic_id));
        Some(if italic { italic_id } else { normal_id })
    }
}

impl PlatformTextSystem for BoundedTextSystem {
    fn add_fonts(&self, fonts: Vec<Cow<'static, [u8]>>) -> Result<()> {
        let result = self.inner.add_fonts(fonts);
        *self
            .bold_cjk_font_ids
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        result
    }

    fn set_missing_glyph_sink(&self, sink: Option<Arc<dyn MissingGlyphSink>>) {
        self.inner.set_missing_glyph_sink(sink);
    }

    fn all_font_names(&self) -> Vec<String> {
        self.inner.all_font_names()
    }

    fn font_id(&self, descriptor: &Font) -> Result<FontId> {
        let inner_id = self.inner.font_id(&Self::mapped_font(descriptor))?;
        if self.bold_cjk_family.is_some()
            && descriptor.weight >= FontWeight::SEMIBOLD
            && inner_id.0 & FONT_ID_TAG_MASK == 0
        {
            let italic_bit = if matches!(descriptor.style, FontStyle::Italic | FontStyle::Oblique) {
                BOLD_CJK_ITALIC_BIT
            } else {
                0
            };
            return Ok(FontId(inner_id.0 | BOLD_CJK_FALLBACK_BIT | italic_bit));
        }
        Ok(inner_id)
    }

    fn prewarm_fonts(&self, font_ids: &[FontId]) {
        if font_ids.iter().any(|&id| Self::is_bold_cjk_tagged(id)) {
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
        if Self::is_bold_cjk_tagged(params.font_id) {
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
        if Self::is_bold_cjk_tagged(params.font_id) {
            self.inner
                .rasterize_glyph(&Self::untag_render_params(params), raster_bounds)
        } else {
            self.inner.rasterize_glyph(params, raster_bounds)
        }
    }

    fn layout_line(&self, text: &str, font_size: Pixels, runs: &[FontRun]) -> LineLayout {
        if !runs.iter().any(|run| Self::is_bold_cjk_tagged(run.font_id)) {
            return self.inner.layout_line(text, font_size, runs);
        }

        let mut expanded: SmallVec<[FontRun; 8]> = SmallVec::with_capacity(runs.len() * 2);
        let mut offset = 0usize;
        for run in runs {
            let run_end = (offset + run.len).min(text.len());
            if !Self::is_bold_cjk_tagged(run.font_id) {
                expanded.push(*run);
                offset = run_end;
                continue;
            }

            let inner_id = Self::untag_font_id(run.font_id);
            let Some(bold_cjk_id) = self.bold_cjk_font_id(Self::is_italic_tagged(run.font_id))
            else {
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

            let mut current_font_id: Option<FontId> = None;
            let mut current_len = 0usize;
            for ch in segment.chars() {
                let target_id = if self.inner.glyph_for_char(inner_id, ch).is_some() {
                    inner_id
                } else if self.inner.glyph_for_char(bold_cjk_id, ch).is_some() {
                    bold_cjk_id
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

    fn background_executor(&self) -> BackgroundExecutor {
        self.inner.background_executor()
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

    fn is_screen_capture_supported(&self) -> bool {
        self.inner.is_screen_capture_supported()
    }

    fn screen_capture_sources(
        &self,
    ) -> oneshot::Receiver<anyhow::Result<Vec<Rc<dyn ScreenCaptureSource>>>> {
        self.inner.screen_capture_sources()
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

/// Asks fontconfig which file backs `family`, refusing a substitution: a
/// fallback match would silently pull in a different face than requested.
fn resolved_system_font_data(family: &str) -> Option<Vec<u8>> {
    let output = Command::new("fc-match")
        .args(["--format=%{family}\t%{file}\n", "--", family])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let (matched_family, path) = stdout.lines().next()?.split_once('\t')?;
    let family_matches = matched_family
        .split(',')
        .any(|candidate| candidate.trim().eq_ignore_ascii_case(family.trim()));
    if !family_matches {
        return None;
    }

    std::fs::read(path.trim()).ok()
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

struct ResolvedSystemBoldCjkFont {
    path: PathBuf,
    families: String,
    langs: String,
}

/// Resolves a bold system CJK font file via fontconfig, rejecting fallback
/// matches whose weight is below [`MIN_FONTCONFIG_BOLD_WEIGHT`] or whose
/// declared `%{lang}` set does not cover `required_lang_prefix`.
fn resolved_system_bold_cjk_font(
    pattern: &str,
    required_lang_prefix: &str,
) -> Option<ResolvedSystemBoldCjkFont> {
    let output = Command::new("fc-match")
        .args([
            "--format=%{family}\t%{weight}\t%{lang}\t%{file}\n",
            "--",
            pattern,
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut fields = stdout.lines().next()?.split('\t');
    let families = fields.next()?.trim();
    let weight: f32 = fields.next()?.trim().parse().ok()?;
    let langs = fields.next()?;
    let path = fields.next()?.trim();
    if weight < MIN_FONTCONFIG_BOLD_WEIGHT
        || path.is_empty()
        || !fontconfig_lang_covers(langs, required_lang_prefix)
    {
        return None;
    }

    Some(ResolvedSystemBoldCjkFont {
        path: PathBuf::from(path),
        families: families.to_string(),
        langs: langs.to_string(),
    })
}

/// Loads matched bold system CJK font files while deduplicating paths so a
/// multi-script TTC is only loaded once, returning `(font_bytes, matched_families)`.
fn resolved_system_bold_cjk_fonts() -> (Vec<Vec<u8>>, Vec<String>) {
    let mut seen_paths = HashSet::new();
    let mut covered_prefixes: Vec<&str> = Vec::new();
    let mut fonts = Vec::new();
    let mut matched_families = Vec::new();

    for &(lang_tag, prefix) in SYSTEM_CJK_LANG_TARGETS {
        if covered_prefixes.contains(&prefix) {
            continue;
        }
        let pattern = format!("sans-serif:lang={lang_tag}:weight=bold");
        let Some(resolved) = resolved_system_bold_cjk_font(&pattern, prefix) else {
            tracing::debug!("fontconfig could not resolve bold CJK font for pattern {pattern:?}");
            continue;
        };
        for &(_, candidate_prefix) in SYSTEM_CJK_LANG_TARGETS {
            if fontconfig_lang_covers(&resolved.langs, candidate_prefix)
                && !covered_prefixes.contains(&candidate_prefix)
            {
                covered_prefixes.push(candidate_prefix);
            }
        }
        for family in resolved.families.split(',') {
            let family = family.trim();
            if !family.is_empty()
                && !matched_families
                    .iter()
                    .any(|existing: &String| existing.eq_ignore_ascii_case(family))
            {
                matched_families.push(family.to_string());
            }
        }
        if !seen_paths.insert(resolved.path.clone()) {
            continue;
        }
        match std::fs::read(&resolved.path) {
            Ok(data) => fonts.push(data),
            Err(error) => {
                tracing::debug!(
                    "failed to read bold system CJK font {:?}: {error}",
                    resolved.path
                );
            }
        }
    }

    (fonts, matched_families)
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

fn preferred_noto_cjk_families_for_locale(locale: &str) -> &'static [&'static str] {
    let normalized = locale
        .split(['.', '@'])
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
        .replace('_', "-");

    if normalized.starts_with("zh-hk") || normalized.starts_with("zh-mo") {
        &[
            "Noto Sans CJK HK",
            "Noto Sans CJK TC",
            "Noto Sans CJK SC",
            "Noto Sans CJK JP",
            "Noto Sans CJK KR",
        ]
    } else if normalized.starts_with("zh-tw") || normalized.starts_with("zh-hant") {
        &[
            "Noto Sans CJK TC",
            "Noto Sans CJK SC",
            "Noto Sans CJK HK",
            "Noto Sans CJK JP",
            "Noto Sans CJK KR",
        ]
    } else if normalized.starts_with("ja") {
        &[
            "Noto Sans CJK JP",
            "Noto Sans CJK SC",
            "Noto Sans CJK TC",
            "Noto Sans CJK KR",
            "Noto Sans CJK HK",
        ]
    } else if normalized.starts_with("ko") {
        &[
            "Noto Sans CJK KR",
            "Noto Sans CJK SC",
            "Noto Sans CJK JP",
            "Noto Sans CJK TC",
            "Noto Sans CJK HK",
        ]
    } else {
        &[
            "Noto Sans CJK SC",
            "Noto Sans CJK TC",
            "Noto Sans CJK HK",
            "Noto Sans CJK JP",
            "Noto Sans CJK KR",
        ]
    }
}

fn select_bold_cjk_family(
    loaded_families: &[String],
    matched_families: &[String],
    locale: &str,
) -> Option<String> {
    for &preferred in preferred_noto_cjk_families_for_locale(locale) {
        if let Some(found) = loaded_families
            .iter()
            .find(|family| family.eq_ignore_ascii_case(preferred))
        {
            return Some(found.clone());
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

    let base_families: HashSet<String> = text_system.all_font_names().into_iter().collect();
    let (bold_cjk_fonts, matched_families) = resolved_system_bold_cjk_fonts();
    let bold_cjk_family = if bold_cjk_fonts.is_empty() {
        None
    } else {
        match text_system.add_fonts(bold_cjk_fonts.into_iter().map(Cow::Owned).collect()) {
            Ok(()) => {
                let added_families: Vec<String> = text_system
                    .all_font_names()
                    .into_iter()
                    .filter(|family| !base_families.contains(family))
                    .collect();
                select_bold_cjk_family(&added_families, &matched_families, &system_locale())
            }
            Err(error) => {
                tracing::warn!("failed to load system bold CJK fonts: {error:#}");
                None
            }
        }
    };

    BoundedTextSystem {
        inner: text_system,
        bold_cjk_family,
        bold_cjk_font_ids: RwLock::new(None),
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
        fn background_executor(&self) -> BackgroundExecutor {
            BackgroundExecutor::new(self.dispatcher.clone())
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
    fn locale_selects_expected_bold_cjk_family() {
        let noto_ttc: Vec<String> = [
            "Noto Sans CJK JP",
            "Noto Sans CJK KR",
            "Noto Sans CJK SC",
            "Noto Sans CJK TC",
            "Noto Sans CJK HK",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let matched = vec!["Noto Sans CJK KR".to_string()];

        assert_eq!(
            select_bold_cjk_family(&noto_ttc, &matched, "zh_CN.UTF-8").as_deref(),
            Some("Noto Sans CJK SC")
        );
        assert_eq!(
            select_bold_cjk_family(&noto_ttc, &matched, "zh_TW.UTF-8").as_deref(),
            Some("Noto Sans CJK TC")
        );
        assert_eq!(
            select_bold_cjk_family(&noto_ttc, &matched, "zh_HK.UTF-8").as_deref(),
            Some("Noto Sans CJK HK")
        );
        assert_eq!(
            select_bold_cjk_family(&noto_ttc, &matched, "ja_JP.UTF-8").as_deref(),
            Some("Noto Sans CJK JP")
        );
        assert_eq!(
            select_bold_cjk_family(&noto_ttc, &matched, "ko_KR.UTF-8").as_deref(),
            Some("Noto Sans CJK KR")
        );
        assert_eq!(
            select_bold_cjk_family(&noto_ttc, &matched, "").as_deref(),
            Some("Noto Sans CJK SC")
        );

        let custom_loaded = vec![
            "Source Han Sans JP".to_string(),
            "Source Han Sans CN".to_string(),
        ];
        let custom_matched = vec!["Source Han Sans CN".to_string()];
        assert_eq!(
            select_bold_cjk_family(&custom_loaded, &custom_matched, "zh_CN.UTF-8").as_deref(),
            Some("Source Han Sans CN")
        );
    }

    #[test]
    fn bold_cjk_uses_distinct_bold_face_when_system_cjk_bold_exists() {
        if resolved_system_bold_cjk_font("sans-serif:lang=zh-cn:weight=bold", "zh").is_none() {
            return;
        }

        let text_system = bounded_text_system();
        // Mirror `assets::load_fonts`: adding the single-weight bundled WQY
        // fallback keeps normal CJK on WQY while bold/semibold routes to the
        // system bold CJK face.
        text_system
            .add_fonts(vec![Cow::Borrowed(crate::assets::WQY_MICROHEI)])
            .expect("add WQY fallback");

        let mut families: Vec<&str> = vec![
            crate::theme::SYSTEM_UI_FONT_FAMILY,
            "sans-serif",
            crate::assets::BUNDLED_CODE_FAMILY,
        ];
        // Single-weight Latin font in the bounded stack, when installed on the host.
        if text_system
            .all_font_names()
            .iter()
            .any(|name| name.eq_ignore_ascii_case("DejaVu Sans"))
        {
            families.push("DejaVu Sans");
        }
        // Also exercise single-weight medium Latin fonts (e.g. SF Pro Display
        // Medium, OS/2 weight 500) when installed on the host.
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
        let bold_cjk_id = text_system
            .bold_cjk_font_id(false)
            .expect("system bold CJK font id");
        assert_ne!(
            wqy_id, bold_cjk_id,
            "system bold CJK face should be distinct from bundled WQY"
        );

        let sample = "默认分支";
        let mixed = "SF Pro 默认分支";
        for family in families {
            let mut normal_font = gpui::font(family);
            normal_font.weight = gpui::FontWeight::NORMAL;
            let mut semibold_font = gpui::font(family);
            semibold_font.weight = gpui::FontWeight::SEMIBOLD;
            let mut bold_font = gpui::font(family);
            bold_font.weight = gpui::FontWeight::BOLD;

            let normal_id = text_system
                .font_id(&normal_font)
                .unwrap_or_else(|err| panic!("normal font id for {family:?}: {err:#}"));
            let semibold_id = text_system
                .font_id(&semibold_font)
                .unwrap_or_else(|err| panic!("semibold font id for {family:?}: {err:#}"));
            let bold_id = text_system
                .font_id(&bold_font)
                .unwrap_or_else(|err| panic!("bold font id for {family:?}: {err:#}"));

            let normal_layout = text_system.layout_line(
                sample,
                gpui::px(14.0),
                &[FontRun {
                    len: sample.len(),
                    font_id: normal_id,
                }],
            );
            let semibold_layout = text_system.layout_line(
                sample,
                gpui::px(14.0),
                &[FontRun {
                    len: sample.len(),
                    font_id: semibold_id,
                }],
            );
            let bold_layout = text_system.layout_line(
                sample,
                gpui::px(14.0),
                &[FontRun {
                    len: sample.len(),
                    font_id: bold_id,
                }],
            );

            let normal_cjk_font = normal_layout.runs[0].font_id;
            let semibold_cjk_font = semibold_layout.runs[0].font_id;
            let bold_cjk_font = bold_layout.runs[0].font_id;

            assert_eq!(
                normal_cjk_font, wqy_id,
                "family {family:?}: normal CJK run must stay on bundled WenQuanYi Micro Hei"
            );
            assert_eq!(
                semibold_cjk_font, bold_cjk_id,
                "family {family:?}: semibold CJK run should resolve to the system bold CJK face"
            );
            assert_eq!(
                bold_cjk_font, bold_cjk_id,
                "family {family:?}: bold CJK run should resolve to the system bold CJK face"
            );

            let mixed_normal = text_system.layout_line(
                mixed,
                gpui::px(14.0),
                &[FontRun {
                    len: mixed.len(),
                    font_id: normal_id,
                }],
            );
            assert_eq!(
                mixed_normal.runs[0].font_id,
                BoundedTextSystem::untag_font_id(normal_id),
                "family {family:?}: normal Latin prefix must stay on the user's selected family"
            );
            assert_eq!(
                mixed_normal.runs.last().expect("cjk run").font_id,
                wqy_id,
                "family {family:?}: normal CJK suffix must stay on bundled WQY"
            );

            let mixed_bold = text_system.layout_line(
                mixed,
                gpui::px(14.0),
                &[FontRun {
                    len: mixed.len(),
                    font_id: bold_id,
                }],
            );
            assert_eq!(
                mixed_bold.runs[0].font_id,
                BoundedTextSystem::untag_font_id(bold_id),
                "family {family:?}: bold Latin prefix must stay on the user's selected family"
            );
            assert_eq!(
                mixed_bold.runs.last().expect("bold cjk run").font_id,
                bold_cjk_id,
                "family {family:?}: bold CJK suffix must use the system bold CJK face"
            );
        }
    }
}
