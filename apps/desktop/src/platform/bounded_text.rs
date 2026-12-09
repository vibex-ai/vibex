//! Linux-only bounded font stack.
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

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::Arc;

use anyhow::Result;
use futures_channel::oneshot;
use gpui::{
    Action, ActivationPolicy, ActivityGuard, AnyWindowHandle, AppLifecyclePhase,
    BackgroundExecutor, Bounds, ClipboardItem, ClipboardReadError, CursorStyle, DevicePixels, Font,
    FontFallbacks, FontId, FontMetrics, FontRun, ForegroundExecutor, GlyphId, GraphicalEnvironment,
    Hsla, Keymap, LineLayout, Menu, MenuItem, MissingGlyphSink, OwnedMenu, PathPromptOptions,
    Pixels, Platform, PlatformDisplay, PlatformGestures, PlatformInfo, PlatformKeyboardLayout,
    PlatformKeyboardMapper, PlatformTextSystem, PlatformWindow, PowerMode, RenderGlyphParams,
    ScreenCaptureSource, Size, SystemNotification, SystemNotificationResponse, Task,
    TextRenderingMode, ThermalState, WindowAppearance, WindowButtonLayout, WindowParams,
    WindowingRequest,
};
use gpui_wgpu::CosmicTextSystem;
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

/// Wraps the platform's text system so the font database stays bounded and the
/// generic family names resolve to bundled families.
struct BoundedTextSystem {
    inner: CosmicTextSystem,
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
        self.inner.add_fonts(fonts)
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

/// Delegates every [`Platform`] call to the real Linux platform, installing the
/// bounded text system.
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
        self.inner.open_window(handle, options)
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

    BoundedTextSystem { inner: text_system }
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
        dispatcher: Arc<TestDispatcher>,
        callbacks: CapturedA11ySlot,
        tree_updates: Arc<AtomicUsize>,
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
}
