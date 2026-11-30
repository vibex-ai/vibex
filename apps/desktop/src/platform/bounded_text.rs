//! Linux-only bounded font stack and `gpui-fast` retained-prepaint guards.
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
//! Finally, `BoundedFontPlatform` wraps every opened Linux `PlatformWindow` in
//! [`GuardedPlatformWindow`] to work around two `gpui-fast 0.1.19` retained
//! prepaint invalidation bugs (fixed upstream in `gpui-fast` PR #201) that
//! otherwise panic in debug builds with `a reused prepaint range changed
//! length`:
//!
//! 1. `accesskit_unix` invokes `A11yCallbacks::deactivation` on its background
//!    AT-SPI thread, flipping GPUI's `active_flag` to `false` before the
//!    foreground executor runs `window.refresh()`. Because `gpui-fast 0.1.19`
//!    only marks `fast::a11y::stale` on inactive → active transitions, any
//!    frame drawn in that window reuses a retained subtree with a non-empty
//!    `fast_a11y_index` while `reuse_prepaint` returns early. Deferring the
//!    inner deactivation callback into `PlatformWindow::prepare_frame` and
//!    returning `true` serializes the transition onto the draw thread with a
//!    synchronous `window.refresh()`.
//! 2. `PlatformTextSystem::add_fonts` advances GPUI's `font_generation`
//!    without invalidating retained subtrees on open windows; returning `true`
//!    from `prepare_frame` whenever our shared font generation advances ensures
//!    every window refreshes before reusing stale `LineLayoutIndex` ranges.

use std::any::Any;
use std::borrow::Cow;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr::NonNull;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::Result;
use futures_channel::oneshot;
use gpui::{
    A11yCallbacks, Action, ActivationPolicy, ActivityGuard, AnyWindowHandle, AppLifecyclePhase,
    BackgroundExecutor, Bounds, Capslock, ClipboardItem, ClipboardReadError, ComposedScene,
    Corners, CursorStyle, Decorations, DevicePixels, DispatchEventResult, ExternalDragPayload,
    Font, FontFallbacks, FontId, FontMetrics, FontRun, ForegroundExecutor, GlyphId, GpuSpecs,
    GraphicalEnvironment, Hsla, KeyDownEvent, Keymap, LineLayout, Menu, MenuItem, MissingGlyphSink,
    NativeViewId, OwnedMenu, PathPromptOptions, Pixels, Platform, PlatformAtlas,
    PlatformCompositionSurface, PlatformDisplay, PlatformGestures, PlatformInfo, PlatformInput,
    PlatformInputHandler, PlatformKeyboardLayout, PlatformKeyboardMapper,
    PlatformSurfaceAttachment, PlatformTextSystem, PlatformWindow, Point, PowerMode, PromptButton,
    PromptLevel, RenderGlyphParams, RequestFrameOptions, ResizeEdge, Scene, ScreenCaptureSource,
    Size, SystemNotification, SystemNotificationResponse, SystemWindowTab, Task,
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

/// The bundled monospace family, for callers outside this module that have to
/// agree with the `monospace` alias this wrapper resolves.
pub fn bundled_code_family() -> &'static str {
    BUNDLED_CODE_FAMILY
}

/// Wraps the platform's text system so the font database stays bounded, the
/// generic family names resolve to bundled families, and every `add_fonts` call
/// increments a shared generation counter observed by [`GuardedPlatformWindow`].
struct BoundedTextSystem {
    inner: CosmicTextSystem,
    font_generation: Arc<AtomicU64>,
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
}

impl PlatformTextSystem for BoundedTextSystem {
    fn add_fonts(&self, fonts: Vec<Cow<'static, [u8]>>) -> Result<()> {
        self.inner.add_fonts(fonts)?;
        self.font_generation.fetch_add(1, Ordering::Release);
        Ok(())
    }

    fn set_missing_glyph_sink(&self, sink: Option<Arc<dyn MissingGlyphSink>>) {
        self.inner.set_missing_glyph_sink(sink);
    }

    fn all_font_names(&self) -> Vec<String> {
        self.inner.all_font_names()
    }

    fn font_id(&self, descriptor: &Font) -> Result<FontId> {
        self.inner.font_id(&Self::mapped_font(descriptor))
    }

    fn prewarm_fonts(&self, font_ids: &[FontId]) {
        self.inner.prewarm_fonts(font_ids)
    }

    fn font_metrics(&self, font_id: FontId) -> FontMetrics {
        self.inner.font_metrics(font_id)
    }

    fn typographic_bounds(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Bounds<f32>> {
        self.inner.typographic_bounds(font_id, glyph_id)
    }

    fn advance(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Size<f32>> {
        self.inner.advance(font_id, glyph_id)
    }

    fn glyph_for_char(&self, font_id: FontId, ch: char) -> Option<GlyphId> {
        self.inner.glyph_for_char(font_id, ch)
    }

    fn glyph_raster_bounds(&self, params: &RenderGlyphParams) -> Result<Bounds<DevicePixels>> {
        self.inner.glyph_raster_bounds(params)
    }

    fn rasterize_glyph(
        &self,
        params: &RenderGlyphParams,
        raster_bounds: Bounds<DevicePixels>,
    ) -> Result<(Size<DevicePixels>, Vec<u8>)> {
        self.inner.rasterize_glyph(params, raster_bounds)
    }

    fn layout_line(&self, text: &str, font_size: Pixels, runs: &[FontRun]) -> LineLayout {
        self.inner.layout_line(text, font_size, runs)
    }

    fn recommended_rendering_mode(&self, font_id: FontId, font_size: Pixels) -> TextRenderingMode {
        self.inner.recommended_rendering_mode(font_id, font_size)
    }

    fn glyph_dilation_for_color(&self, color: Hsla) -> u8 {
        self.inner.glyph_dilation_for_color(color)
    }
}

#[derive(Default)]
struct A11yDeactivationState {
    deactivation: Option<Box<dyn Fn() + Send + 'static>>,
    pending_deactivation: bool,
}

/// Wraps a Linux [`PlatformWindow`] so `prepare_frame` forces a full GPUI
/// refresh whenever accessibility deactivates or new fonts are loaded.
struct GuardedPlatformWindow {
    inner: Box<dyn PlatformWindow>,
    font_generation: Arc<AtomicU64>,
    seen_font_generation: AtomicU64,
    a11y_state: Arc<Mutex<A11yDeactivationState>>,
}

impl GuardedPlatformWindow {
    fn new(inner: Box<dyn PlatformWindow>, font_generation: Arc<AtomicU64>) -> Self {
        let initial_generation = font_generation.load(Ordering::Acquire);
        Self {
            inner,
            font_generation,
            seen_font_generation: AtomicU64::new(initial_generation),
            a11y_state: Arc::new(Mutex::new(A11yDeactivationState::default())),
        }
    }
}

impl HasWindowHandle for GuardedPlatformWindow {
    fn window_handle(&self) -> std::result::Result<WindowHandle<'_>, HandleError> {
        self.inner.window_handle()
    }
}

impl HasDisplayHandle for GuardedPlatformWindow {
    fn display_handle(&self) -> std::result::Result<DisplayHandle<'_>, HandleError> {
        self.inner.display_handle()
    }
}

impl PlatformWindow for GuardedPlatformWindow {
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
        let mut invalidate = self.inner.prepare_frame();

        let current_font_gen = self.font_generation.load(Ordering::Acquire);
        if self
            .seen_font_generation
            .swap(current_font_gen, Ordering::AcqRel)
            != current_font_gen
        {
            invalidate = true;
        }

        {
            let mut guard = self
                .a11y_state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if guard.pending_deactivation {
                guard.pending_deactivation = false;
                if let Some(deactivation) = guard.deactivation.as_ref() {
                    deactivation();
                }
                invalidate = true;
            }
        }

        invalidate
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
        let state = self.a11y_state.clone();
        {
            let mut guard = state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.deactivation = Some(callbacks.deactivation);
            guard.pending_deactivation = false;
        }

        let activation_state = state.clone();
        let inner_activation = callbacks.activation;
        let activation = Box::new(move || {
            let mut guard = activation_state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.pending_deactivation = false;
            inner_activation()
        });

        let deactivation_state = state;
        let deactivation = Box::new(move || {
            let mut guard = deactivation_state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.pending_deactivation = true;
        });

        self.inner.a11y_init(A11yCallbacks {
            activation,
            action: callbacks.action,
            deactivation,
        });
    }

    fn a11y_tree_update(&self, tree_update: accesskit::TreeUpdate) {
        self.inner.a11y_tree_update(tree_update);
    }

    fn a11y_update_window_bounds(&self) {
        self.inner.a11y_update_window_bounds();
    }

    #[cfg(test)]
    fn render_to_image(&self, scene: &Scene) -> Result<image::RgbaImage> {
        self.inner.render_to_image(scene)
    }
}

/// Delegates every [`Platform`] call to the real Linux platform, installing the
/// bounded text system and wrapping opened windows with
/// [`GuardedPlatformWindow`].
struct BoundedFontPlatform {
    inner: Rc<dyn Platform>,
    text_system: Arc<dyn PlatformTextSystem>,
    font_generation: Arc<AtomicU64>,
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
        let window = self.inner.open_window(handle, options)?;
        Ok(Box::new(GuardedPlatformWindow::new(
            window,
            self.font_generation.clone(),
        )))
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

fn bounded_text_system(font_generation: Arc<AtomicU64>) -> BoundedTextSystem {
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

    BoundedTextSystem {
        inner: text_system,
        font_generation,
    }
}

fn wrap_platform(inner: Rc<dyn Platform>) -> Rc<dyn Platform> {
    let font_generation = Arc::new(AtomicU64::new(0));
    Rc::new(BoundedFontPlatform {
        inner,
        text_system: Arc::new(bounded_text_system(font_generation.clone())),
        font_generation,
    })
}

/// The Linux platform with Vibex's bounded font stack and retained-prepaint
/// invalidation guards installed.
pub fn platform() -> Rc<dyn Platform> {
    wrap_platform(gpui_platform::current_platform(false))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{
        App, AppContext as _, Application, Context, Entity, InteractiveElement as _, IntoElement,
        ParentElement as _, Render, StatefulInteractiveElement as _, Window, WindowOptions, div,
    };
    use std::sync::atomic::AtomicUsize;

    type CapturedA11ySlot = Arc<Mutex<Option<A11yCallbacks>>>;

    /// Captures the `A11yCallbacks` installed by `Window::new` while delegating
    /// every other `PlatformWindow` method to a headless Linux window.
    struct A11yHookWindow {
        inner: Box<dyn PlatformWindow>,
        callbacks: CapturedA11ySlot,
        tree_updates: Arc<AtomicUsize>,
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
        callbacks: CapturedA11ySlot,
        tree_updates: Arc<AtomicUsize>,
    }

    impl Platform for A11yHookPlatform {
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
            self.inner.text_system()
        }
        fn run(&self, on_finish_launching: Box<dyn 'static + FnOnce()>) {
            // Run synchronously without entering the Linux event loop so tests
            // control frame timing and foreground task draining explicitly.
            on_finish_launching();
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
            Ok(Box::new(A11yHookWindow {
                inner: window,
                callbacks: self.callbacks.clone(),
                tree_updates: self.tree_updates.clone(),
            }))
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
        guarded: bool,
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
        let hook_platform: Rc<dyn Platform> = Rc::new(A11yHookPlatform {
            inner: gpui_platform::current_platform(true),
            callbacks: callbacks.clone(),
            tree_updates: tree_updates.clone(),
        });
        let platform = if guarded {
            wrap_platform(hook_platform)
        } else {
            hook_platform
        };

        Application::with_platform(platform).run(move |cx| {
            let window = cx
                .open_window(WindowOptions::default(), |_, cx| {
                    let child = cx.new(|_| RetainedChildView);
                    cx.new(|_| RetainedRootView { tick: 0, child })
                })
                .expect("open headless window");
            let root = window.entity(cx).expect("root entity");
            body(cx, window.into(), root, callbacks, tree_updates);
        });
    }

    #[test]
    fn a11y_deactivation_before_refresh_does_not_panic_reused_prepaint() {
        run_a11y_harness(true, |cx, window, root, callbacks, tree_updates| {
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

            // Dirty only the root so `RetainedChildView` would be reused unless
            // `GuardedPlatformWindow::prepare_frame` forces a refresh.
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
        run_a11y_harness(true, |cx, window, root, callbacks, tree_updates| {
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
                "re-activation before prepare_frame must keep accessibility active"
            );
        });
    }

    #[test]
    fn add_fonts_without_refresh_windows_does_not_panic_reused_prepaint() {
        run_a11y_harness(true, |cx, window, root, _callbacks, _tree_updates| {
            // First frame caches `RetainedChildView`'s line layout range at the
            // initial font generation.
            draw_frame(cx, window);

            // Load a font directly through `TextSystem::add_fonts` without
            // calling `cx.refresh_windows()`.
            cx.text_system()
                .add_fonts(vec![Cow::Borrowed(crate::assets::IBM_PLEX_SANS_REGULAR)])
                .expect("add bundled font");

            // Dirty only the root; `GuardedPlatformWindow::prepare_frame` must
            // observe the font generation bump and refresh the window.
            cx.update_entity(&root, |root, cx| {
                root.tick += 1;
                cx.notify();
            });
            draw_frame(cx, window);
        });
    }

    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "a reused prepaint range changed length")]
    fn unguarded_a11y_deactivation_reproduces_gpui_fast_prepaint_panic() {
        run_a11y_harness(false, |cx, window, root, callbacks, _tree_updates| {
            {
                let guard = callbacks.lock().unwrap();
                let cb = guard.as_ref().expect("a11y callbacks installed");
                assert!((cb.activation)().is_some());
            }
            draw_frame(cx, window);

            {
                let guard = callbacks.lock().unwrap();
                let cb = guard.as_ref().expect("a11y callbacks installed");
                (cb.deactivation)();
            }

            cx.update_entity(&root, |root, cx| {
                root.tick += 1;
                cx.notify();
            });
            draw_frame(cx, window);
        });
    }

    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "a reused prepaint range changed length")]
    fn unguarded_add_fonts_reproduces_gpui_fast_prepaint_panic() {
        run_a11y_harness(false, |cx, window, root, _callbacks, _tree_updates| {
            draw_frame(cx, window);

            cx.text_system()
                .add_fonts(vec![Cow::Borrowed(crate::assets::IBM_PLEX_SANS_REGULAR)])
                .expect("add bundled font");

            cx.update_entity(&root, |root, cx| {
                root.tick += 1;
                cx.notify();
            });
            draw_frame(cx, window);
        });
    }
}
