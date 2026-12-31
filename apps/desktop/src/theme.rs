use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU16, AtomicUsize, Ordering};

use crate::typography::{apply_code_font_weight, apply_terminal_visuals};
use gpui::{App, Hsla, Window, WindowAppearance, px};
use gpui_component::{
    IconName, Theme, ThemeMode as ComponentThemeMode,
    highlighter::{HighlightTheme, HighlightThemeStyle},
};
use vibex_desktop_model::{
    AppearanceUiState, SIDEBAR_FROSTED_GLASS_MAX_OPACITY_PERCENT,
    SIDEBAR_FROSTED_GLASS_MIN_OPACITY_PERCENT, ThemeMode, ThemeSelection,
};
use vibex_ui::{
    CODE_TYPOGRAPHY, GpuiThemeMode, INTERFACE_TYPOGRAPHY, RADII, SHADOWS_ENABLED, ThemeColorToken,
    ThemeDefinition, default_theme, semantic_token as catalog_token, theme_index,
};

use crate::motion::{mix, set_pause_inactive_animation, set_user_reduced_motion};

/// How the kit's caret blinks.
///
/// The kit's default is a 500 ms blink with no idle timeout, which is the
/// behavior every other desktop text field has; a reader who asked for reduced
/// motion gets a steady caret instead, because a blinking one is motion that no
/// setting can otherwise turn off. The kit reads this from its own theme global
/// and copies it to the base layer, so the editor and every input follow.
fn cursor_blink_policy(appearance: &AppearanceUiState) -> gpui_base::input::CursorBlink {
    use gpui_base::input::CursorBlink;
    if appearance.reduced_motion {
        CursorBlink::steady()
    } else {
        CursorBlink::default()
    }
}

pub use vibex_ui::{
    TOKEN_PRODUCT_VISUAL_SOURCE, TOKEN_SCHEMA_VERSION, TOKEN_SOURCE_PATH, TOKEN_SOURCE_SHA256,
};

/// What is painted behind the workbench's surfaces.
///
/// The appearance pass maps the same palette either way; the backdrop only
/// decides whether the theme's containers let an image through.
///
/// The theme is a process-wide value that every window paints from, so a window
/// that publishes an appearance has to pass the backdrop the workbench
/// resolved: one that decided differently would repaint every other window with
/// its own choice. A window that never publishes one — the computer panel opens
/// without an appearance pass — simply paints the palette it finds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Backdrop {
    /// The theme's own page color, opaque.
    #[default]
    Theme,
    /// A user image behind the surfaces, so the containers fade to let it show.
    Wallpaper,
}

impl Backdrop {
    /// Whether a user image is painted behind the surfaces.
    pub fn is_wallpaper(self) -> bool {
        matches!(self, Self::Wallpaper)
    }

    /// The backdrop that goes with an appearance whose wallpaper resolves.
    pub fn for_wallpaper(wallpaper: bool) -> Self {
        if wallpaper {
            Self::Wallpaper
        } else {
            Self::Theme
        }
    }
}

/// The palette the renderer is currently painting with, per appearance.
///
/// Colors are read imperatively at paint time through [`semantic_color`],
/// which has no `App` handle to consult, so the active catalog position is
/// mirrored here whenever the selection changes. `UNSET` resolves to the
/// catalog default, which is what the very first frame and any unit test that
/// never installs a theme see.
const UNSET: usize = usize::MAX;

static ACTIVE_LIGHT: AtomicUsize = AtomicUsize::new(UNSET);
static ACTIVE_DARK: AtomicUsize = AtomicUsize::new(UNSET);

/// Whether a wallpaper is painted behind the surfaces.
///
/// Mirrored alongside the catalog position, for the same reason: a container
/// color is read at paint time through [`semantic_color`], which has no `App`
/// handle to consult. The surfaces the workbench paints come from both places —
/// the framework's theme and the shared catalog — and only the catalog path can
/// be resolved here, so this is what keeps a card from staying opaque while the
/// panel behind it lets the image through.
static WALLPAPER: AtomicBool = AtomicBool::new(false);

/// Whether the docked left sidebar currently uses a frosted-glass / acrylic
/// surface. Mirrored here so paint helpers without `VibexWorkbench` access
/// (selected-row, sidebar button variants, and frosted secondary surfaces)
/// stay aligned with the active appearance.
static SIDEBAR_FROSTED_GLASS: AtomicBool = AtomicBool::new(false);

/// Whether high-contrast mode is currently active. Mirrored alongside
/// [`SIDEBAR_FROSTED_GLASS`] so paint-time frosted secondary surfaces keep
/// their elevated contrast floor without needing an `AppearanceUiState` handle.
static HIGH_CONTRAST: AtomicBool = AtomicBool::new(false);

/// Fixed high-coverage frosted-glass tint opacity for secondary floating
/// surfaces (dropdowns, context menus, popovers, tooltips, and command panels)
/// when frosted glass is enabled.
///
/// In-window popups sit directly over sharp text and icons inside the same
/// window without per-element backdrop blur, so the tint stays near-opaque
/// (`0.97` dark / `0.98` light) to prevent underlying text ghosting while
/// keeping frosted specular rims, elevation shadows, and translucent inner
/// overlay chrome active. Decoupled from `sidebar_frosted_glass_opacity_percent`
/// so lowering the sidebar slider never degrades overlay legibility.
pub const FROSTED_POPOVER_OPACITY_DARK: f32 = 0.97;
pub const FROSTED_POPOVER_OPACITY_LIGHT: f32 = 0.98;
pub const FROSTED_POPOVER_OPACITY_HIGH_CONTRAST_DARK: f32 = 1.0;
pub const FROSTED_POPOVER_OPACITY_HIGH_CONTRAST_LIGHT: f32 = 1.0;

/// Fixed high-coverage frosted-glass tint opacity for floating sidebar overlays
/// (hover-peek and narrow-window drawer) when frosted glass is enabled.
pub const FROSTED_FLOATING_SIDEBAR_OPACITY_DARK: f32 = 0.96;
pub const FROSTED_FLOATING_SIDEBAR_OPACITY_LIGHT: f32 = 0.97;
pub const FROSTED_FLOATING_SIDEBAR_OPACITY_HIGH_CONTRAST_DARK: f32 = 1.0;
pub const FROSTED_FLOATING_SIDEBAR_OPACITY_HIGH_CONTRAST_LIGHT: f32 = 1.0;

/// Whether the docked left sidebar currently renders on a frosted-glass surface.
pub fn sidebar_frosted_glass_enabled() -> bool {
    SIDEBAR_FROSTED_GLASS.load(Ordering::Relaxed)
}

/// Synchronizes the process-wide frosted-sidebar flag.
pub fn set_sidebar_frosted_glass_active(enabled: bool) {
    SIDEBAR_FROSTED_GLASS.store(enabled, Ordering::Relaxed);
}

/// Whether high-contrast mode is currently mirrored for paint-time helpers.
pub fn high_contrast_enabled() -> bool {
    HIGH_CONTRAST.load(Ordering::Relaxed)
}

/// Fixed frosted-glass tint alpha for secondary floating surfaces (dropdowns,
/// context menus, popovers, tooltips, and command palettes).
pub fn frosted_popover_opacity(is_dark: bool, high_contrast: bool) -> f32 {
    match (is_dark, high_contrast) {
        (true, true) => FROSTED_POPOVER_OPACITY_HIGH_CONTRAST_DARK,
        (false, true) => FROSTED_POPOVER_OPACITY_HIGH_CONTRAST_LIGHT,
        (true, false) => FROSTED_POPOVER_OPACITY_DARK,
        (false, false) => FROSTED_POPOVER_OPACITY_LIGHT,
    }
}

/// Secondary floating surface fill (`popover`) resolved for an explicit
/// [`AppearanceUiState`].
///
/// When frosted glass is enabled, applies the fixed high-legibility frosted
/// glass density regardless of `sidebar_frosted_glass_opacity_percent`.
pub fn popover_surface(appearance: &AppearanceUiState, is_dark: bool) -> Hsla {
    let authored = semantic_color_for(&active_theme(model_mode(is_dark)), "popover");
    if appearance.sidebar_frosted_glass {
        authored.alpha(frosted_popover_opacity(is_dark, appearance.high_contrast))
    } else if wallpaper_backdrop() {
        vibex_ui::wallpaper_surface("popover", authored, is_dark)
    } else {
        authored
    }
}

/// Popover / dropdown surface fill inside the opaque Settings modal.
///
/// Keeps Settings dropdowns and overflow menus aligned with the fixed frosted
/// glass density when frosted glass is enabled, while staying solid opaque over
/// wallpapers when frosted glass is off.
pub fn settings_popover_surface(is_dark: bool) -> Hsla {
    let authored = semantic_color_for(&active_theme(model_mode(is_dark)), "popover").alpha(1.0);
    if sidebar_frosted_glass_enabled() {
        authored.alpha(frosted_popover_opacity(is_dark, high_contrast_enabled()))
    } else {
        authored
    }
}

/// Surface fill for floating sidebar overlays (hover-preview and drawer) when
/// frosted glass is enabled, using a fixed readable tint density independent
/// of the docked sidebar opacity slider.
pub fn floating_sidebar_surface(appearance: &AppearanceUiState, is_dark: bool) -> Hsla {
    if !appearance.sidebar_frosted_glass {
        return semantic_color("sidebar", is_dark);
    }
    let authored = semantic_color_for(&active_theme(model_mode(is_dark)), "sidebar");
    let alpha = match (is_dark, appearance.high_contrast) {
        (true, true) => FROSTED_FLOATING_SIDEBAR_OPACITY_HIGH_CONTRAST_DARK,
        (false, true) => FROSTED_FLOATING_SIDEBAR_OPACITY_HIGH_CONTRAST_LIGHT,
        (true, false) => FROSTED_FLOATING_SIDEBAR_OPACITY_DARK,
        (false, false) => FROSTED_FLOATING_SIDEBAR_OPACITY_LIGHT,
    };
    authored.alpha(alpha)
}

/// Outer 1 px border color for secondary floating surfaces (dropdowns, custom
/// popovers, and command panels).
///
/// When frosted glass is enabled (outside high-contrast mode, which raises
/// `theme.border` directly), paints a subtle specular glass rim aligned with
/// the frosted sidebar chrome.
pub fn popover_border_color(theme: &Theme) -> Hsla {
    if sidebar_frosted_glass_enabled() && !high_contrast_enabled() {
        return theme
            .foreground
            .alpha(if theme.is_dark() { 0.14 } else { 0.11 });
    }
    theme.border
}

/// Active unscaled window zoom (`window_scale_percent`, 75–200) and unscaled
/// typography sizes mirrored whenever [`apply_appearance`] runs, so embedded
/// `nsh_platform_gpui::AppView` hosts can separate `set_ui_scale` (interface
/// zoom) from `set_font_scale` (typography scale) without reading scaled
/// `cx.theme().font_size` back out.
static ACTIVE_WINDOW_SCALE_PERCENT: AtomicU16 = AtomicU16::new(100);
static ACTIVE_INTERFACE_FONT_SIZE_PX: AtomicU16 = AtomicU16::new(0);
static ACTIVE_CODE_FONT_SIZE_PX: AtomicU16 = AtomicU16::new(0);

/// Active desktop window zoom percentage (`75..=200`), defaulting to `100`.
pub fn active_window_scale_percent() -> u16 {
    ACTIVE_WINDOW_SCALE_PERCENT
        .load(Ordering::Relaxed)
        .clamp(75, 200)
}

/// Active unscaled desktop interface font size in pixels, falling back to
/// `fallback` before [`apply_appearance`] has run (e.g. headless unit tests).
pub fn active_interface_font_size_px(fallback: u16) -> u16 {
    let stored = ACTIVE_INTERFACE_FONT_SIZE_PX.load(Ordering::Relaxed);
    if stored == 0 {
        fallback.clamp(11, 22)
    } else {
        stored.clamp(11, 22)
    }
}

/// Active unscaled desktop code font size in pixels, falling back to
/// `fallback` before [`apply_appearance`] has run.
pub fn active_code_font_size_px(fallback: u16) -> u16 {
    let stored = ACTIVE_CODE_FONT_SIZE_PX.load(Ordering::Relaxed);
    if stored == 0 {
        fallback.clamp(10, 22)
    } else {
        stored.clamp(10, 22)
    }
}

/// Point the paint-time palette at the backdrop it is drawing over.
///
/// Called by [`apply_appearance`] before it reads any token, next to
/// [`set_active_selection`] and for the same reason.
fn set_wallpaper_backdrop(backdrop: Backdrop) {
    WALLPAPER.store(backdrop.is_wallpaper(), Ordering::Relaxed);
}

fn wallpaper_backdrop() -> bool {
    WALLPAPER.load(Ordering::Relaxed)
}

/// Whether a custom or theme-pack wallpaper is currently painted behind the
/// workbench surfaces.
pub fn wallpaper_backdrop_active() -> bool {
    wallpaper_backdrop()
}

fn mode_slot(mode: GpuiThemeMode) -> &'static AtomicUsize {
    match mode {
        GpuiThemeMode::Light => &ACTIVE_LIGHT,
        GpuiThemeMode::Dark => &ACTIVE_DARK,
    }
}

fn model_mode(dark: bool) -> GpuiThemeMode {
    if dark {
        GpuiThemeMode::Dark
    } else {
        GpuiThemeMode::Light
    }
}

/// The theme variant the renderer is painting with for `mode`.
pub fn active_theme(mode: GpuiThemeMode) -> Arc<ThemeDefinition> {
    let index = mode_slot(mode).load(Ordering::Relaxed);
    if index == UNSET {
        return default_theme(mode);
    }
    vibex_ui::theme_at(index).unwrap_or_else(|| default_theme(mode))
}

/// The catalog position a selection resolves to for `mode`, or [`UNSET`].
///
/// Pure, so the mapping is testable without mutating the process-wide slots
/// that other tests read.
fn selection_index(selection: &ThemeSelection, mode: GpuiThemeMode) -> usize {
    let requested = match mode {
        GpuiThemeMode::Light => selection.light(),
        GpuiThemeMode::Dark => selection.dark(),
    };
    // A stale or cross-appearance id resolves to the default here rather than
    // being stored, so `active_theme` never has to correct it.
    requested
        .and_then(|id| theme_index(id, mode))
        .unwrap_or(UNSET)
}

/// Point the paint-time palette at `selection`.
///
/// Called by [`apply_appearance`] before it reads any token, so the whole
/// palette — including the colors the gpui-component theme is built from — is
/// resolved against the same variant.
pub fn set_active_selection(selection: &ThemeSelection) {
    for mode in GpuiThemeMode::ALL {
        mode_slot(mode).store(selection_index(selection, mode), Ordering::Relaxed);
    }
}

/// The code font a run uses when the reader has not chosen one.
///
/// The one place the default is named. It has to be a family the process
/// actually loaded: GPUI panics on a family it cannot resolve, and its own
/// fallback cascade ends on a proportional face, which breaks the terminal
/// grid rather than merely looking different.
///
/// Linux is the platform this cannot be delegated: `gpui_base`'s typography
/// default names `DejaVu Sans Mono`, and the Linux font database is bounded to
/// the bundled faces plus a couple of system ones (see
/// [`crate::platform::bounded_text`]) — `DejaVu Sans Mono` is not among them.
/// The gpui-component probe would then swap in a stand-in that is missing too
/// and land on `.SystemUIFont`, i.e. the bundled *sans* face. Naming the
/// bundled code family here keeps the default monospaced.
pub fn default_mono_font_family() -> gpui::SharedString {
    #[cfg(target_os = "macos")]
    {
        "Menlo".into()
    }
    #[cfg(target_os = "windows")]
    {
        "Consolas".into()
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        crate::assets::BUNDLED_CODE_FAMILY.into()
    }
}

/// Virtual family GPUI maps to the active platform's native UI font
/// (`Segoe UI` / `Microsoft YaHei UI` on Windows via DirectWrite,
/// `.AppleSystemUIFont` on macOS, and the bounded sans fallback on Linux).
pub const SYSTEM_UI_FONT_FAMILY: &str = ".SystemUIFont";

/// Filters a persisted interface-font selection against the families available
/// on the current platform.
///
/// DirectWrite on Windows and `fontdb` (`ttf-parser`) on Linux reject the
/// bundled WOFF2 `Inter Variable` faces. When persisted state from an earlier
/// install still names `"Inter Variable"` and no family by that name is
/// installed, treat the selection as `None` (System UI) rather than letting
/// GPUI's missing-font cascade fall back to `DejaVu Sans` at Regular weight
/// (which collapses all bold/semibold Latin and CJK runs) or hijack the UI
/// onto `Lilex`.
pub fn effective_interface_font_selection<'a>(
    configured: Option<&'a str>,
    available_families: &[String],
) -> Option<&'a str> {
    effective_interface_font_selection_with(
        configured,
        cfg!(any(target_os = "windows", target_os = "linux")),
        available_families,
    )
}

fn effective_interface_font_selection_with<'a>(
    configured: Option<&'a str>,
    require_installed_bundled_inter: bool,
    available_families: &[String],
) -> Option<&'a str> {
    let family = configured?.trim();
    if family.is_empty() {
        return None;
    }
    if require_installed_bundled_inter
        && family.eq_ignore_ascii_case(INTERFACE_TYPOGRAPHY.family)
        && !available_families
            .iter()
            .any(|candidate| candidate.eq_ignore_ascii_case(family))
    {
        return None;
    }
    Some(family)
}

#[cfg(test)]
fn resolve_interface_font_family_with(
    configured: Option<&str>,
    require_installed_bundled_inter: bool,
    available_families: &[String],
) -> gpui::SharedString {
    effective_interface_font_selection_with(
        configured,
        require_installed_bundled_inter,
        available_families,
    )
    .unwrap_or(SYSTEM_UI_FONT_FAMILY)
    .to_string()
    .into()
}

static BUNDLED_INTERFACE_FONT_AVAILABLE_CACHE: std::sync::LazyLock<
    std::sync::Mutex<Option<(u64, bool)>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(None));

fn bundled_interface_font_available(cx: &App) -> bool {
    let generation = crate::platform::font_table_generation();
    #[cfg(not(test))]
    {
        let cached = *BUNDLED_INTERFACE_FONT_AVAILABLE_CACHE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some((cached_generation, available)) = cached
            && cached_generation == generation
        {
            return available;
        }
    }
    let available = cx
        .text_system()
        .all_font_names()
        .iter()
        .any(|name| name.eq_ignore_ascii_case(INTERFACE_TYPOGRAPHY.family));
    *BUNDLED_INTERFACE_FONT_AVAILABLE_CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some((generation, available));
    available
}

fn resolve_interface_font_family(configured: Option<&str>, cx: &App) -> gpui::SharedString {
    let Some(family) = configured
        .map(str::trim)
        .filter(|family| !family.is_empty())
    else {
        return SYSTEM_UI_FONT_FAMILY.into();
    };
    if cfg!(any(target_os = "windows", target_os = "linux"))
        && family.eq_ignore_ascii_case(INTERFACE_TYPOGRAPHY.family)
    {
        return if bundled_interface_font_available(cx) {
            family.to_string().into()
        } else {
            SYSTEM_UI_FONT_FAMILY.into()
        };
    }
    family.to_string().into()
}

fn shared_code_font_family() -> gpui::SharedString {
    match CODE_TYPOGRAPHY.family {
        "platform_monospace" => default_mono_font_family(),
        unsupported => panic!("unsupported shared GPUI code-font policy: {unsupported}"),
    }
}

/// Load user theme files from `<home>/themes` into the shared catalog without
/// touching `vibex.db`.
///
/// Called on the startup UI thread so local theme files resolve on the first
/// frame without blocking on SQLite before the runtime acquires the home lock.
pub fn install_user_theme_files(home: &std::path::Path) {
    let _ = reload_user_and_plugin_themes(home, Vec::new());
}

/// Load user theme files from `home` and enabled plugin themes from `vibex.db`
/// into the shared catalog.
///
/// A file that does not compile is reported and skipped — it never keeps the
/// app from starting, and never hides the themes in its valid siblings.
pub fn install_user_themes(home: &std::path::Path) {
    let _ = reload_installed_themes(home);
}

/// Reloads user theme files from `home` alongside every enabled theme plugin
/// persisted in `home/vibex.db` into the shared hot-reloadable catalog.
pub fn reload_installed_themes(home: &std::path::Path) -> vibex_ui::ThemeCatalogReloadSummary {
    let (registrations, visuals_batch) = collect_enabled_plugin_themes_and_visuals(home);
    crate::plugin_theme_visuals::replace_all_visuals(visuals_batch);
    reload_user_and_plugin_themes(home, registrations)
}

static LAST_APPLIED_APPEARANCE: std::sync::LazyLock<
    std::sync::Mutex<Option<(AppearanceUiState, Backdrop)>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(None));

static ACTIVE_LIVE_PREVIEW_PAIR: std::sync::LazyLock<std::sync::Mutex<Option<(String, String)>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(None));

/// Returns the theme IDs currently displayed for `(Light, Dark)`.
pub fn current_displayed_theme_pair() -> (String, String) {
    (
        active_theme(GpuiThemeMode::Light).id.to_string(),
        active_theme(GpuiThemeMode::Dark).id.to_string(),
    )
}

/// Returns `true` while a transient plugin theme try-on preview is active.
pub fn has_live_plugin_theme_preview() -> bool {
    ACTIVE_LIVE_PREVIEW_PAIR
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .is_some()
}

/// Re-synchronizes system Light/Dark mode while keeping an active live plugin
/// theme preview (and its staged Theme Pack v2 visuals) intact, while updating
/// the remembered saved appearance so reverting later restores cleanly.
pub fn resync_live_plugin_theme_preview_system_appearance(
    saved_appearance: &AppearanceUiState,
    backdrop: Backdrop,
    window: &mut Window,
    cx: &mut App,
) {
    *LAST_APPLIED_APPEARANCE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) =
        Some((saved_appearance.clone(), backdrop));
    let preview_pair = ACTIVE_LIVE_PREVIEW_PAIR
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    if let Some((light_id, dark_id)) = preview_pair {
        let mut appearance = saved_appearance.clone();
        appearance.theme_selection.light = Some(light_id);
        appearance.theme_selection.dark = Some(dark_id);
        apply_appearance_inner(&appearance, backdrop, Some(window), cx, false);
    } else {
        apply_appearance_inner(saved_appearance, backdrop, Some(window), cx, true);
    }
}

/// Reloads user + enabled plugin themes from disk and immediately reapplies
/// the active desktop appearance across GPUI and all mounted NSH views.
pub fn reapply_installed_themes(home: &std::path::Path, window: Option<&mut Window>, cx: &mut App) {
    *ACTIVE_LIVE_PREVIEW_PAIR
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    let _ = reload_installed_themes(home);
    let saved = LAST_APPLIED_APPEARANCE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    if let Some((appearance, backdrop)) = saved {
        apply_appearance_inner(&appearance, backdrop, window, cx, false);
    }
}

/// Reloads user + enabled plugin themes from disk while preserving the exact
/// `(active_light_id, active_dark_id)` theme pair currently painted on screen
/// (without clearing an active live preview or snapping onto a newly scaffolded
/// theme before the AI begins working).
pub fn reload_installed_themes_keeping_active_pair(
    home: &std::path::Path,
    active_light_id: &str,
    active_dark_id: &str,
    window: Option<&mut Window>,
    cx: &mut App,
) {
    if has_live_plugin_theme_preview() {
        return;
    }
    let _ = reload_installed_themes(home);
    let saved = LAST_APPLIED_APPEARANCE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    if let Some((mut appearance, backdrop)) = saved {
        appearance.theme_selection.light = Some(active_light_id.to_owned());
        appearance.theme_selection.dark = Some(active_dark_id.to_owned());
        apply_appearance_inner(&appearance, backdrop, window, cx, false);
    }
}

/// Reloads enabled remote plugin themes while preserving the exact
/// `(active_light_id, active_dark_id)` theme pair currently painted on screen.
pub fn reload_remote_plugin_themes_keeping_active_pair(
    home: &std::path::Path,
    payloads: Vec<vibex_core::PluginEnabledThemePayload>,
    active_light_id: &str,
    active_dark_id: &str,
    window: Option<&mut Window>,
    cx: &mut App,
) {
    if has_live_plugin_theme_preview() {
        return;
    }
    let (registrations, visuals_batch) = compile_remote_plugin_theme_payloads(payloads);
    crate::plugin_theme_visuals::replace_all_visuals(visuals_batch);
    let _ = reload_user_and_plugin_themes(home, registrations);
    let saved = LAST_APPLIED_APPEARANCE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    if let Some((mut appearance, backdrop)) = saved {
        appearance.theme_selection.light = Some(active_light_id.to_owned());
        appearance.theme_selection.dark = Some(active_dark_id.to_owned());
        apply_appearance_inner(&appearance, backdrop, window, cx, false);
    }
}

fn compile_remote_plugin_theme_payloads(
    payloads: Vec<vibex_core::PluginEnabledThemePayload>,
) -> (
    Vec<vibex_ui::PluginThemeRegistration>,
    crate::plugin_theme_visuals::ThemeVisualsRegistry,
) {
    let mut registrations = Vec::new();
    let mut visuals_batch = crate::plugin_theme_visuals::ThemeVisualsRegistry::default();
    for payload in payloads {
        match vibex_ui::load_plugin_themes_str(
            payload.plugin_id.as_str(),
            &payload.plugin_slug,
            &payload.version,
            &payload.theme_json,
        ) {
            Ok((compiled, errors)) => {
                for error in &errors {
                    tracing::warn!(
                        plugin = %payload.plugin_id,
                        code = error.stable_code(),
                        "remote plugin theme entry skipped: {error}"
                    );
                }
                crate::plugin_theme_visuals::collect_visuals_for_optional_source(
                    &mut visuals_batch,
                    None,
                    &payload.contribution,
                    &compiled,
                );
                registrations.extend(compiled);
            }
            Err(error) => {
                tracing::warn!(
                    plugin = %payload.plugin_id,
                    code = error.stable_code(),
                    "remote plugin theme file skipped: {error}"
                );
            }
        }
    }
    (registrations, visuals_batch)
}

/// Loads enabled plugin themes received from a remote authority alongside the
/// desktop's local user themes and immediately reapplies the active appearance.
pub fn reapply_remote_plugin_themes(
    home: &std::path::Path,
    payloads: Vec<vibex_core::PluginEnabledThemePayload>,
    window: Option<&mut Window>,
    cx: &mut App,
) {
    *ACTIVE_LIVE_PREVIEW_PAIR
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    let (registrations, visuals_batch) = compile_remote_plugin_theme_payloads(payloads);
    crate::plugin_theme_visuals::replace_all_visuals(visuals_batch);
    let _ = reload_user_and_plugin_themes(home, registrations);
    let saved = LAST_APPLIED_APPEARANCE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    if let Some((appearance, backdrop)) = saved {
        apply_appearance_inner(&appearance, backdrop, window, cx, false);
    }
}

/// Reads and compiles all theme contributions from a live local plugin
/// directory and its current `manifest` (strictly confined to `directory`).
fn compile_live_plugin_themes_from_dir(
    plugin_id: &vibex_core::PluginId,
    plugin_slug: &str,
    directory: &std::path::Path,
    manifest: &vibex_core::PluginManifest,
    visuals_batch: &mut crate::plugin_theme_visuals::ThemeVisualsRegistry,
) -> Result<Vec<vibex_ui::PluginThemeRegistration>, String> {
    const MAX_LIVE_THEME_JSON_BYTES: usize = 2 * 1024 * 1024;
    let canonical_root = std::fs::canonicalize(directory).map_err(|err| err.to_string())?;
    let mut compiled_all = Vec::new();
    let mut last_error: Option<String> = None;

    for contrib in &manifest.contributes.themes {
        if !vibex_core::is_safe_plugin_relative_path(&contrib.path) {
            continue;
        }
        let candidate = directory.join(&contrib.path);
        let Ok(meta) = std::fs::symlink_metadata(&candidate) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            continue;
        }
        let Ok(resolved) = std::fs::canonicalize(&candidate) else {
            continue;
        };
        if !resolved.starts_with(&canonical_root) {
            continue;
        }
        let theme_json = match crate::plugin_host::router::read_regular_file_utf8_bounded(
            &resolved,
            MAX_LIVE_THEME_JSON_BYTES,
        ) {
            Ok(raw) => raw,
            Err(err) => {
                last_error = Some(format!("{err:?}"));
                continue;
            }
        };
        match vibex_ui::load_plugin_themes_str(
            plugin_id.as_str(),
            plugin_slug,
            &manifest.version,
            &theme_json,
        ) {
            Ok((compiled, errors)) => {
                if compiled.is_empty() {
                    if let Some(err) = errors.first() {
                        last_error = Some(err.to_string());
                    }
                    continue;
                }
                crate::plugin_theme_visuals::collect_visuals_for_source(
                    visuals_batch,
                    directory,
                    contrib,
                    &compiled,
                );
                compiled_all.extend(compiled);
            }
            Err(err) => {
                last_error = Some(err.to_string());
            }
        }
    }

    if compiled_all.is_empty() {
        return Err(
            last_error.unwrap_or_else(|| "theme plugin produced no valid palettes".to_owned())
        );
    }
    Ok(compiled_all)
}

/// Live-previews a local theme plugin straight from `directory` and its latest
/// validated `manifest` (including Theme Pack v2 wallpapers, decorations,
/// icon overrides, and border/ambient effects) without modifying persisted
/// appearance selection.
///
/// When the files on disk are temporarily invalid (mid-edit), returns `Err`
/// without altering the currently displayed theme or visuals.
pub fn preview_live_plugin_theme_from_dir(
    home: &std::path::Path,
    plugin_id: &vibex_core::PluginId,
    plugin_slug: &str,
    directory: &std::path::Path,
    manifest: &vibex_core::PluginManifest,
    window: Option<&mut Window>,
    cx: &mut App,
) -> Result<(Option<String>, Option<String>), String> {
    let (mut registrations, mut visuals_batch) = collect_enabled_plugin_themes_and_visuals(home);
    registrations.retain(|reg| reg.plugin_id != plugin_id.as_str());
    let compiled = compile_live_plugin_themes_from_dir(
        plugin_id,
        plugin_slug,
        directory,
        manifest,
        &mut visuals_batch,
    )?;

    let light_id = compiled
        .iter()
        .find(|r| r.definition.mode == GpuiThemeMode::Light)
        .map(|r| r.definition.id.as_ref().to_owned());
    let dark_id = compiled
        .iter()
        .find(|r| r.definition.mode == GpuiThemeMode::Dark)
        .map(|r| r.definition.id.as_ref().to_owned());

    crate::plugin_theme_visuals::replace_all_visuals(visuals_batch);
    registrations.extend(compiled);
    let _ = reload_user_and_plugin_themes(home, registrations);

    let (mut appearance, backdrop) = LAST_APPLIED_APPEARANCE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
        .unwrap_or_else(|| (AppearanceUiState::default(), Backdrop::Theme));
    let preview_light = light_id
        .clone()
        .or_else(|| appearance.theme_selection.light.clone())
        .unwrap_or_else(|| vibex_ui::default_theme_id(GpuiThemeMode::Light).to_owned());
    let preview_dark = dark_id
        .clone()
        .or_else(|| appearance.theme_selection.dark.clone())
        .unwrap_or_else(|| vibex_ui::default_theme_id(GpuiThemeMode::Dark).to_owned());

    *ACTIVE_LIVE_PREVIEW_PAIR
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) =
        Some((preview_light.clone(), preview_dark.clone()));

    appearance.theme_selection.light = Some(preview_light);
    appearance.theme_selection.dark = Some(preview_dark);
    apply_appearance_inner(&appearance, backdrop, window, cx, false);
    Ok((light_id, dark_id))
}

/// Reloads installed themes with one local dev plugin's live on-disk `manifest`
/// overriding the SQLite snapshot, and reapplies the active appearance (useful
/// for hot-reloading Theme Pack v2 manifest edits even outside AI authoring).
pub fn reapply_installed_themes_with_live_dir_override(
    home: &std::path::Path,
    plugin_id: &vibex_core::PluginId,
    plugin_slug: &str,
    directory: &std::path::Path,
    manifest: &vibex_core::PluginManifest,
    window: Option<&mut Window>,
    cx: &mut App,
) -> Result<(Option<String>, Option<String>), String> {
    let (mut registrations, mut visuals_batch) = collect_enabled_plugin_themes_and_visuals(home);
    registrations.retain(|reg| reg.plugin_id != plugin_id.as_str());
    let compiled = compile_live_plugin_themes_from_dir(
        plugin_id,
        plugin_slug,
        directory,
        manifest,
        &mut visuals_batch,
    )?;
    let light_id = compiled
        .iter()
        .find(|r| r.definition.mode == GpuiThemeMode::Light)
        .map(|r| r.definition.id.as_ref().to_owned());
    let dark_id = compiled
        .iter()
        .find(|r| r.definition.mode == GpuiThemeMode::Dark)
        .map(|r| r.definition.id.as_ref().to_owned());

    crate::plugin_theme_visuals::replace_all_visuals(visuals_batch);
    registrations.extend(compiled);
    let _ = reload_user_and_plugin_themes(home, registrations);

    let saved = LAST_APPLIED_APPEARANCE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    if let Some((appearance, backdrop)) = saved {
        apply_appearance_inner(&appearance, backdrop, window, cx, false);
    }
    Ok((light_id, dark_id))
}

/// Live-previews an AI-authored theme plugin from remote enabled theme payloads
/// without modifying persisted appearance selection.
pub fn preview_live_plugin_theme_from_remote_payloads(
    home: &std::path::Path,
    plugin_id: Option<&vibex_core::PluginId>,
    plugin_slug: &str,
    payloads: Vec<vibex_core::PluginEnabledThemePayload>,
    window: Option<&mut Window>,
    cx: &mut App,
) -> Result<(Option<String>, Option<String>), String> {
    let (registrations, visuals_batch) = compile_remote_plugin_theme_payloads(payloads);
    let matches_target = |reg: &vibex_ui::PluginThemeRegistration| -> bool {
        plugin_id.is_some_and(|pid| reg.plugin_id == pid.as_str()) || reg.plugin_slug == plugin_slug
    };
    let light_id = registrations
        .iter()
        .find(|r| matches_target(r) && r.definition.mode == GpuiThemeMode::Light)
        .map(|r| r.definition.id.as_ref().to_owned());
    let dark_id = registrations
        .iter()
        .find(|r| matches_target(r) && r.definition.mode == GpuiThemeMode::Dark)
        .map(|r| r.definition.id.as_ref().to_owned());
    if light_id.is_none() && dark_id.is_none() {
        return Err("remote theme plugin produced no valid palettes".to_owned());
    }

    crate::plugin_theme_visuals::replace_all_visuals(visuals_batch);
    let _ = reload_user_and_plugin_themes(home, registrations);

    let (mut appearance, backdrop) = LAST_APPLIED_APPEARANCE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
        .unwrap_or_else(|| (AppearanceUiState::default(), Backdrop::Theme));
    let preview_light = light_id
        .clone()
        .or_else(|| appearance.theme_selection.light.clone())
        .unwrap_or_else(|| vibex_ui::default_theme_id(GpuiThemeMode::Light).to_owned());
    let preview_dark = dark_id
        .clone()
        .or_else(|| appearance.theme_selection.dark.clone())
        .unwrap_or_else(|| vibex_ui::default_theme_id(GpuiThemeMode::Dark).to_owned());

    *ACTIVE_LIVE_PREVIEW_PAIR
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) =
        Some((preview_light.clone(), preview_dark.clone()));

    appearance.theme_selection.light = Some(preview_light);
    appearance.theme_selection.dark = Some(preview_dark);
    apply_appearance_inner(&appearance, backdrop, window, cx, false);
    Ok((light_id, dark_id))
}

/// Temporarily paints a candidate plugin theme live across the desktop without
/// persisting changes to SQLite, including Theme Pack v2 wallpapers,
/// decorations, effects, and icon overrides when `visuals_source` is provided.
///
/// Returns the resolved `(light_id, dark_id)` pair applied for the preview.
/// Call [`revert_live_plugin_theme_preview`] to restore the saved theme cleanly.
#[allow(clippy::too_many_arguments)]
pub fn preview_live_plugin_theme(
    home: &std::path::Path,
    plugin_id: &vibex_core::PluginId,
    plugin_slug: &str,
    theme_id: &str,
    theme_json: &str,
    visuals_source: Option<(
        Option<&std::path::Path>,
        &vibex_core::PluginThemeContribution,
    )>,
    window: Option<&mut Window>,
    cx: &mut App,
) -> Result<(String, String), String> {
    let (compiled, errors) =
        vibex_ui::load_plugin_themes_str(plugin_id.as_str(), plugin_slug, "preview", theme_json)
            .map_err(|error| error.to_string())?;
    if compiled.is_empty() {
        let reason = errors
            .first()
            .map(ToString::to_string)
            .unwrap_or_else(|| "theme preview contained no valid palettes".to_owned());
        return Err(reason);
    }

    // When a theme pack ships paired Light and Dark palettes, match each mode
    // to its corresponding palette so "Try theme" looks right immediately in
    // either desktop appearance.
    let light_id = compiled
        .iter()
        .find(|r| r.definition.id == theme_id && r.definition.mode == GpuiThemeMode::Light)
        .or_else(|| {
            compiled
                .iter()
                .find(|r| r.definition.mode == GpuiThemeMode::Light)
        })
        .map(|r| r.definition.id.as_ref().to_owned())
        .unwrap_or_else(|| theme_id.to_owned());
    let dark_id = compiled
        .iter()
        .find(|r| r.definition.id == theme_id && r.definition.mode == GpuiThemeMode::Dark)
        .or_else(|| {
            compiled
                .iter()
                .find(|r| r.definition.mode == GpuiThemeMode::Dark)
        })
        .map(|r| r.definition.id.as_ref().to_owned())
        .unwrap_or_else(|| theme_id.to_owned());

    let (mut registrations, mut visuals_batch) = collect_enabled_plugin_themes_and_visuals(home);
    // Replace any existing registrations from the same plugin so previewing a
    // newer release never loses to an already-installed version in the catalog.
    registrations.retain(|reg| reg.plugin_id != plugin_id.as_str());
    if let Some((asset_dir, contribution)) = visuals_source {
        crate::plugin_theme_visuals::collect_visuals_for_optional_source(
            &mut visuals_batch,
            asset_dir,
            contribution,
            &compiled,
        );
    }
    crate::plugin_theme_visuals::replace_all_visuals(visuals_batch);
    registrations.extend(compiled);
    let _ = reload_user_and_plugin_themes(home, registrations);

    *ACTIVE_LIVE_PREVIEW_PAIR
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) =
        Some((light_id.clone(), dark_id.clone()));

    let (mut appearance, backdrop) = LAST_APPLIED_APPEARANCE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
        .unwrap_or_else(|| (AppearanceUiState::default(), Backdrop::Theme));
    appearance.theme_selection.light = Some(light_id.clone());
    appearance.theme_selection.dark = Some(dark_id.clone());
    apply_appearance_inner(&appearance, backdrop, window, cx, false);
    Ok((light_id, dark_id))
}

/// Resolves the installed Light and Dark palette IDs belonging to a plugin
/// slug from the live theme catalog (used when committing "Install & apply" or
/// "Apply theme").
pub fn resolved_plugin_theme_pair(plugin_slug: &str) -> (Option<String>, Option<String>) {
    let prefix = format!("{plugin_slug}--");
    let light_id = vibex_ui::themes_for(GpuiThemeMode::Light)
        .find(|def| def.id.starts_with(&prefix))
        .map(|def| def.id.as_ref().to_owned());
    let dark_id = vibex_ui::themes_for(GpuiThemeMode::Dark)
        .find(|def| def.id.starts_with(&prefix))
        .map(|def| def.id.as_ref().to_owned());
    (light_id, dark_id)
}

/// Restores the saved desktop theme and removes any transient preview palette.
pub fn revert_live_plugin_theme_preview(
    home: &std::path::Path,
    window: Option<&mut Window>,
    cx: &mut App,
) {
    reapply_installed_themes(home, window, cx);
}

/// Injects a transient candidate theme plugin payload into the live catalog so
/// users can try on a marketplace or local theme without modifying persisted
/// SQLite state. Call [`reload_installed_themes`] to revert cleanly.
pub fn apply_plugin_theme_preview(
    home: &std::path::Path,
    plugin_id: &vibex_core::PluginId,
    plugin_slug: &str,
    theme_json: &str,
) -> Result<vibex_ui::ThemeCatalogReloadSummary, String> {
    let (compiled, errors) =
        vibex_ui::load_plugin_themes_str(plugin_id.as_str(), plugin_slug, "preview", theme_json)
            .map_err(|error| error.to_string())?;
    if compiled.is_empty() {
        let reason = errors
            .first()
            .map(ToString::to_string)
            .unwrap_or_else(|| "theme preview contained no valid palettes".to_owned());
        return Err(reason);
    }
    let (mut registrations, visuals_batch) = collect_enabled_plugin_themes_and_visuals(home);
    crate::plugin_theme_visuals::replace_all_visuals(visuals_batch);
    registrations.extend(compiled);
    Ok(reload_user_and_plugin_themes(home, registrations))
}

fn collect_enabled_plugin_themes_and_visuals(
    home: &std::path::Path,
) -> (
    Vec<vibex_ui::PluginThemeRegistration>,
    crate::plugin_theme_visuals::ThemeVisualsRegistry,
) {
    let db_path = home.join("vibex.db");
    if !db_path.is_file() {
        return (
            Vec::new(),
            crate::plugin_theme_visuals::ThemeVisualsRegistry::default(),
        );
    }
    let service = vibex_config_switch::PluginConfigService::new(home, db_path);
    let sources = match service.collect_enabled_plugin_themes() {
        Ok(sources) => sources,
        Err(error) => {
            tracing::warn!(
                code = %error.code,
                "failed to collect enabled plugin themes: {error}"
            );
            return (
                Vec::new(),
                crate::plugin_theme_visuals::ThemeVisualsRegistry::default(),
            );
        }
    };
    let mut registrations = Vec::new();
    let mut visuals_batch = crate::plugin_theme_visuals::ThemeVisualsRegistry::default();
    for source in sources {
        match vibex_ui::load_plugin_themes_str(
            source.plugin_id.as_str(),
            &source.plugin_slug,
            &source.version,
            &source.theme_json,
        ) {
            Ok((compiled, errors)) => {
                for error in &errors {
                    tracing::warn!(
                        plugin = %source.plugin_id,
                        code = error.stable_code(),
                        "plugin theme entry skipped: {error}"
                    );
                }
                crate::plugin_theme_visuals::collect_visuals_for_source(
                    &mut visuals_batch,
                    &source.install_dir,
                    &source.contribution,
                    &compiled,
                );
                registrations.extend(compiled);
            }
            Err(error) => {
                tracing::warn!(
                    plugin = %source.plugin_id,
                    code = error.stable_code(),
                    "plugin theme file skipped: {error}"
                );
            }
        }
    }
    (registrations, visuals_batch)
}

/// Reloads user theme files from `home` alongside enabled plugin themes into
/// the shared hot-reloadable catalog without requiring a desktop restart.
pub fn reload_user_and_plugin_themes(
    home: &std::path::Path,
    plugin_themes: Vec<vibex_ui::PluginThemeRegistration>,
) -> vibex_ui::ThemeCatalogReloadSummary {
    let safe_mode = crate::is_safe_mode();
    let plugin_themes = if safe_mode {
        crate::plugin_theme_visuals::replace_all_visuals(
            crate::plugin_theme_visuals::ThemeVisualsRegistry::default(),
        );
        Vec::new()
    } else {
        plugin_themes
    };
    let directory = vibex_ui::theme_directory(home);
    let (user_themes, errors) = if safe_mode {
        (Vec::new(), Vec::new())
    } else {
        vibex_ui::load_directory(&directory)
    };
    for (path, error) in &errors {
        tracing::warn!(
            code = error.stable_code(),
            path = %path.display(),
            "user theme skipped during reload: {error}"
        );
    }
    let summary = vibex_ui::reload_dynamic_themes(user_themes, plugin_themes);
    if summary.user_theme_count > 0 || summary.plugin_theme_count > 0 {
        tracing::info!(
            generation = summary.generation,
            user_count = summary.user_theme_count,
            plugin_count = summary.plugin_theme_count,
            skipped = summary.skipped_invalid_plugin_ids,
            directory = %directory.display(),
            "theme catalog reloaded"
        );
    }
    summary
}

fn shared_highlight_theme(mode: GpuiThemeMode) -> Arc<HighlightTheme> {
    let definition = active_theme(mode);
    // A user theme's highlight block is validated structurally when its file
    // loads, but only the highlighter can reject a style it cannot use. Fall
    // back to the appearance's built-in block rather than failing the frame.
    let style = serde_json::from_str::<HighlightThemeStyle>(&definition.highlight_json)
        .or_else(|error| {
            tracing::warn!(
                theme = %definition.id,
                "syntax highlight block rejected, using the built-in one: {error}"
            );
            serde_json::from_str::<HighlightThemeStyle>(&default_theme(mode).highlight_json)
        })
        .expect("built-in syntax highlight tokens must be valid");
    // `HighlightTheme` is `#[non_exhaustive]`, so it is built from the kit's own
    // theme for the appearance and then given ours; a field the kit adds later
    // keeps that appearance's default instead of breaking this constructor.
    let (mut theme, appearance) = match mode {
        GpuiThemeMode::Light => (HighlightTheme::default_light(), ComponentThemeMode::Light),
        GpuiThemeMode::Dark => (HighlightTheme::default_dark(), ComponentThemeMode::Dark),
    };
    let highlight = Arc::make_mut(&mut theme);
    highlight.name = definition.name.to_string();
    highlight.appearance = appearance;
    highlight.style = style;
    theme
}

fn apply_semantic_popover_colors(theme: &mut Theme, is_dark: bool) {
    let popover = semantic_color("popover", is_dark);
    let popover_foreground = semantic_color("popover-foreground", is_dark);
    theme.popover = popover;
    theme.tokens.popover = popover.into();
    theme.popover_foreground = popover_foreground;
    theme.tokens.popover_foreground = popover_foreground.into();
}

fn apply_semantic_highlight_colors(theme: &mut Theme, is_dark: bool) {
    let accent = semantic_color("accent", is_dark);
    let accent_foreground = semantic_color("accent-foreground", is_dark);
    theme.accent = accent;
    theme.tokens.accent = accent.into();
    theme.accent_foreground = accent_foreground;
    theme.tokens.accent_foreground = accent_foreground.into();

    let sidebar_accent = semantic_color("sidebar-accent", is_dark);
    let sidebar_accent_foreground = semantic_color("sidebar-accent-foreground", is_dark);
    theme.sidebar_accent = sidebar_accent;
    theme.tokens.sidebar_accent = sidebar_accent.into();
    theme.sidebar_accent_foreground = sidebar_accent_foreground;
    theme.tokens.sidebar_accent_foreground = sidebar_accent_foreground.into();
}

/// State-wash tone shared by hover, active, and selected fills. Quoted in
/// dark-mode terms: dark paints a soft-white wash, light the tone-flipped
/// soft-black — the same alpha family the dark tuning established.
///
/// The wash is a scrim, not a palette color: its *lightness* is fixed at the
/// pole that reads as "raised" for the appearance, while hue and a damped
/// chroma follow the active theme's background so a warm or tinted palette
/// gets a wash in its own family instead of a neutral grey one.
fn state_wash(is_dark: bool, alpha: f32) -> Hsla {
    let background = semantic_color("background", is_dark);
    let pole = if is_dark { 0.92 } else { 0.10 };
    gpui::hsla(background.h, background.s * WASH_CHROMA_SCALE, pole, alpha)
}

/// How much of the background's chroma survives into a wash. Enough to keep
/// the wash in the theme's family, low enough that it never reads as a color.
const WASH_CHROMA_SCALE: f32 = 0.35;

/// Appearance-calibrated wash alphas. Light surfaces turn muddy under dark-mode
/// scrim opacities, so light stays subtle while dark keeps clear elevation.
const HOVER_WASH_ALPHA_LIGHT: f32 = 0.045;
const HOVER_WASH_ALPHA_DARK: f32 = 0.065;
const ACTIVE_WASH_ALPHA_LIGHT: f32 = 0.075;
const ACTIVE_WASH_ALPHA_DARK: f32 = 0.105;

/// Hover wash for interactive rows, buttons, and tabs (theme-independent —
/// callers blending it per-frame through `motion::hover_blend` need a value,
/// not a borrow of the global theme).
pub fn hover_wash(is_dark: bool) -> Hsla {
    state_wash(
        is_dark,
        if is_dark {
            HOVER_WASH_ALPHA_DARK
        } else {
            HOVER_WASH_ALPHA_LIGHT
        },
    )
}

/// Active/pressed and selected wash.
pub fn active_wash(is_dark: bool) -> Hsla {
    state_wash(
        is_dark,
        if is_dark {
            ACTIVE_WASH_ALPHA_DARK
        } else {
            ACTIVE_WASH_ALPHA_LIGHT
        },
    )
}

/// Shared semantic glyph for refresh/reload controls across desktop surfaces.
pub fn refresh_icon() -> IconName {
    IconName::RefreshCw
}

/// How far the tab-strip plate leans from the page toward `muted`.
///
/// Enough that the selected folder tab — filled with the page color — lifts off
/// the strip, and that the unselected tabs' muted ink still reads on it.
const TAB_STRIP_PLATE_MIX: f32 = 0.60;

/// The plate a tab strip paints behind its tabs.
///
/// A folder tab fills its selected shape with the page color and leaves its
/// unselected siblings transparent, so the strip under them is what the tabs
/// are read against: it has to differ from the page, or the selected tab and
/// the strip become one surface.
///
/// `muted` is opaque and one step above the page in every bundled theme, but at
/// full strength it is the button plate. Mixed onto the page instead, the strip
/// lands between the two, and it is mixed here rather than painted as a
/// translucent wash so the tone does not depend on what happens to sit behind
/// the strip (the page, a card, or a wallpaper). Every strip takes this one
/// value, so the editor, session-group, Composer and terminal strips match.
pub fn tab_strip_plate(theme: &Theme) -> Hsla {
    theme
        .background
        .blend(theme.muted.opacity(TAB_STRIP_PLATE_MIX))
}

/// The shared top-bar baseline height across workbench panes (Session Group tab
/// strip, Editor tab strip, Terminal header, and Right Rail header), so their
/// horizontal dividers align on a single 36px baseline.
pub const WORKBENCH_PANE_HEADER_HEIGHT: f32 = 36.0;

/// The fill a module panel paints behind its rows.
///
/// A module is a titled block of rows — a settings group, a Provider section,
/// a record card — and every one of them takes this same fill so the two
/// places that show modules, Settings and the configuration center, read as
/// one surface rather than two near-misses.
///
/// The fill is solid rather than a translucent wash. Modules nest (a traffic
/// section holds stat tiles), and two washes of one color compound into a
/// darker patch wherever they overlap, so a card read a different tone
/// depending on what happened to sit behind it. Solid, the tone is one value
/// however deep it stacks, and in a light appearance it is the neutral plate
/// itself rather than a grayed page — gray over white muddies toward a dirty
/// warm beige once it meets the ink washes. A dark appearance flattens the same
/// wash onto the page up front, so its plate is opaque too.
///
/// Modules are not outlined. The fill separates them from the page, and a
/// hairline around every card boxed the content in instead of letting the
/// tone do that work.
pub fn module_surface(is_dark: bool) -> Hsla {
    if is_dark {
        semantic_color("background", is_dark).blend(semantic_color("card", is_dark).opacity(0.35))
    } else {
        semantic_color("muted", is_dark)
    }
}

/// The fill a tile paints when it sits *on* a module.
///
/// A stat tile inside a section cannot take [`module_surface`] again: solid,
/// the two would land on one color and the tile would dissolve into the card.
/// The tile therefore climbs to the raised card, which is one step above the
/// module in every appearance — pure white on the light module, the lighter
/// card on the dark one — so the module reads as the ground and the tiles as
/// the cards laid on it.
pub fn module_tile_surface(is_dark: bool) -> Hsla {
    semantic_color("card", is_dark)
}

/// Shared grouped card container for secondary surfaces (Usage, Remote Access,
/// Operator Access, Management), keeping corner radius, border hairline, and
/// surface tone uniform across the desktop app.
pub fn grouped_card(cx: &App) -> gpui::Div {
    use gpui::Styled as _;
    let theme = Theme::global(cx);
    gpui_component::v_flex()
        .w_full()
        .min_w_0()
        .rounded_lg()
        .border_1()
        .border_color(theme.border)
        .bg(module_surface(theme.is_dark()))
}

/// The native appearance a theme asks the platform's window chrome to adopt.
///
/// macOS draws its inactive traffic lights — and the window border — from the
/// application's effective `NSAppearance`, not from the pixels behind them. A
/// light theme left on a dark Mac therefore gets near-white inactive buttons
/// over a light title bar: they read as gone until the window is focused or
/// hovered, while every other app shows a dimmed trio. Pinning the native
/// appearance to the theme keeps the chrome and the surfaces on one side.
///
/// `None` clears the override so AppKit follows the system setting again —
/// which is exactly what the `System` theme wants.
fn pinned_native_appearance(theme: ThemeMode) -> Option<WindowAppearance> {
    match theme {
        ThemeMode::Light => Some(WindowAppearance::Light),
        ThemeMode::Dark => Some(WindowAppearance::Dark),
        ThemeMode::System => None,
    }
}

/// What [`pin_native_appearance`] last published, in the form the atomic can
/// hold. `UNSET` only exists for the first pass and for tests.
const NATIVE_APPEARANCE_UNSET: u8 = 0;
const NATIVE_APPEARANCE_SYSTEM: u8 = 1;
const NATIVE_APPEARANCE_LIGHT: u8 = 2;
const NATIVE_APPEARANCE_DARK: u8 = 3;

/// The tag [`pin_native_appearance`] stores for a requested theme.
const fn native_appearance_tag(theme: ThemeMode) -> u8 {
    match theme {
        ThemeMode::Light => NATIVE_APPEARANCE_LIGHT,
        ThemeMode::Dark => NATIVE_APPEARANCE_DARK,
        ThemeMode::System => NATIVE_APPEARANCE_SYSTEM,
    }
}

/// The process-wide tag of the native appearance the current pass published.
///
/// The appearance pass runs on every theme edit, every window bind, and — in
/// the `System` theme — from the appearance observer itself. Publishing
/// `NSApplication.appearance` each time posts AppKit notifications that bring
/// the observer back around, so a pass that would republish the value it
/// already published has to be a no-op.
static PINNED_NATIVE_APPEARANCE: AtomicU8 = AtomicU8::new(NATIVE_APPEARANCE_UNSET);

/// Publishes the theme's appearance to the platform's window chrome.
///
/// Called first in [`apply_appearance`], before the theme mode is resolved:
/// the `System` branch reads the window appearance, so an override left over
/// from the previous theme would otherwise be read back as the system's own.
fn pin_native_appearance(theme: ThemeMode, cx: &App) {
    let wanted = native_appearance_tag(theme);
    if PINNED_NATIVE_APPEARANCE.swap(wanted, Ordering::Relaxed) == wanted {
        return;
    }
    cx.set_window_appearance(pinned_native_appearance(theme));
}

pub fn apply_appearance(
    appearance: &AppearanceUiState,
    backdrop: Backdrop,
    window: Option<&mut Window>,
    cx: &mut App,
) {
    apply_appearance_inner(appearance, backdrop, window, cx, true);
}

fn apply_appearance_inner(
    appearance: &AppearanceUiState,
    backdrop: Backdrop,
    window: Option<&mut Window>,
    cx: &mut App,
    remember: bool,
) {
    if remember {
        *ACTIVE_LIVE_PREVIEW_PAIR
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        *LAST_APPLIED_APPEARANCE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) =
            Some((appearance.clone(), backdrop));
    }
    // Pin the native chrome to the theme before anything reads the appearance.
    pin_native_appearance(appearance.theme, cx);
    match appearance.theme {
        ThemeMode::Light => Theme::change(ComponentThemeMode::Light, window, cx),
        ThemeMode::Dark => Theme::change(ComponentThemeMode::Dark, window, cx),
        ThemeMode::System => {
            if window.is_some() || !cx.has_global::<Theme>() {
                Theme::sync_system_appearance(window, cx);
            } else {
                // On Linux `cx.window_appearance()` falls back to Light when no
                // `Window` handle is supplied, which would spuriously flip a
                // Dark Wayland/X11 session into Light during background theme
                // reloads or plugin previews. Preserve the already-resolved mode.
                let current_mode = Theme::global(cx).mode;
                Theme::change(current_mode, None, cx);
            }
        }
    }
    // Install the selection before any token is read: everything below — the
    // highlight theme, the component colors, the washes — resolves against the
    // variant this points at, and so does every paint after it. The backdrop
    // goes with it, because whether a container lets an image through is part
    // of the color it resolves to.
    set_active_selection(&appearance.theme_selection);
    let effective_backdrop = if backdrop.is_wallpaper()
        || crate::plugin_theme_visuals::active_wallpaper(Theme::global(cx).is_dark()).is_some()
    {
        Backdrop::Wallpaper
    } else {
        backdrop
    };
    set_wallpaper_backdrop(effective_backdrop);
    set_sidebar_frosted_glass_active(appearance.sidebar_frosted_glass);
    HIGH_CONTRAST.store(appearance.high_contrast, Ordering::Relaxed);
    // Keep gpui's global animation flag in step with the user preference: the
    // vendored gpui snaps every `with_animation` element (modal slides, menu
    // fades, entrance lifts) to its end state and schedules no frames while it
    // is set — the app-side `Transition` checks stay as a second guard. The
    // workbench window ORs in its own "not active" pause through the same
    // helper, but only when the user asked for that pause, so a background
    // window keeps animating by default.
    set_user_reduced_motion(appearance.reduced_motion, cx);
    set_pause_inactive_animation(appearance.pause_inactive_animation, cx);
    ACTIVE_WINDOW_SCALE_PERCENT.store(
        appearance.window_scale_percent.clamp(75, 200),
        Ordering::Relaxed,
    );
    ACTIVE_INTERFACE_FONT_SIZE_PX.store(
        appearance.interface_font.size.clamp(11, 22),
        Ordering::Relaxed,
    );
    ACTIVE_CODE_FONT_SIZE_PX.store(appearance.code_font.size.clamp(10, 22), Ordering::Relaxed);
    let cursor_blink = cursor_blink_policy(appearance);
    let interface_font_family =
        resolve_interface_font_family(appearance.interface_font.family.as_deref(), cx);
    Theme::update(cx, |theme| {
        // The caret is the one animation the user cannot see turned off
        // anywhere else: every input draws it, so the reduce-motion preference
        // has to reach the kit's own policy rather than the app's transitions.
        theme.cursor_blink = cursor_blink;
        theme.font_family = interface_font_family;
        theme.font_size = scaled_font_size(
            appearance.interface_font.size,
            appearance.window_scale_percent,
        );
        theme.mono_font_family = appearance
            .code_font
            .family
            .as_deref()
            .map(gpui::SharedString::from)
            .unwrap_or_else(shared_code_font_family);
        theme.mono_font_size =
            scaled_font_size(appearance.code_font.size, appearance.window_scale_percent);
        theme.radius = px(RADII.control_px);
        theme.radius_lg = px(RADII.large_px);
        theme.shadow = SHADOWS_ENABLED;
        let is_dark = theme.is_dark();
        theme.highlight_theme = shared_highlight_theme(model_mode(is_dark));
        apply_semantic_popover_colors(theme, is_dark);
        apply_semantic_highlight_colors(theme, is_dark);
        // Full semantic mapping — every interactive surface resolves from the
        // shared token source so the two appearances stay in one tuned
        // relationship (dark is the authored one; light flips tone, not layout).
        let background = semantic_color("background", is_dark);
        let foreground = semantic_color("foreground", is_dark);
        let secondary = semantic_color("secondary", is_dark);
        let secondary_foreground = semantic_color("secondary-foreground", is_dark);
        let muted = semantic_color("muted", is_dark);
        let muted_foreground = semantic_color("muted-foreground", is_dark);
        let accent = semantic_color("accent", is_dark);
        let border = semantic_color("border", is_dark);
        let input = semantic_color("input", is_dark);
        let ring = semantic_color("ring", is_dark);
        let sidebar = semantic_color("sidebar", is_dark);
        let sidebar_foreground = semantic_color("sidebar-foreground", is_dark);
        let hover = hover_wash(is_dark);
        let active = active_wash(is_dark);

        theme.background = background;
        theme.tokens.background = background.into();
        theme.foreground = foreground;
        theme.tokens.foreground = foreground.into();
        theme.secondary = secondary;
        theme.tokens.secondary = secondary.into();
        theme.secondary_foreground = secondary_foreground;
        theme.tokens.secondary_foreground = secondary_foreground.into();
        theme.muted = muted;
        theme.tokens.muted = muted.into();
        theme.muted_foreground = muted_foreground;
        theme.tokens.muted_foreground = muted_foreground.into();
        theme.primary = semantic_color("primary", is_dark);
        theme.tokens.primary = theme.primary.into();
        theme.primary_foreground = semantic_color("primary-foreground", is_dark);
        theme.tokens.primary_foreground = theme.primary_foreground.into();
        theme.border = border;
        theme.tokens.border = border.into();
        theme.input = input;
        theme.tokens.input = input.into();
        theme.ring = ring;
        theme.tokens.ring = ring.into();
        theme.sidebar = sidebar;
        theme.tokens.sidebar = sidebar.into();
        theme.sidebar_foreground = sidebar_foreground;
        theme.tokens.sidebar_foreground = sidebar_foreground.into();
        theme.sidebar_primary = semantic_color("sidebar-primary", is_dark);
        theme.tokens.sidebar_primary = theme.sidebar_primary.into();
        theme.sidebar_primary_foreground = semantic_color("sidebar-primary-foreground", is_dark);
        theme.tokens.sidebar_primary_foreground = theme.sidebar_primary_foreground.into();
        theme.sidebar_border = semantic_color("sidebar-border", is_dark);
        theme.tokens.sidebar_border = theme.sidebar_border.into();
        // Hover/active washes and their derived component plates. Component hover
        // plates stay opaque-ready (raised pills never swap to translucent washes),
        // so they compose the wash over the surface they sit on.
        theme.accent = accent;
        theme.accent_foreground = semantic_color("accent-foreground", is_dark);
        theme.list_hover = hover;
        theme.tokens.list_hover = hover.into();
        theme.table_hover = hover;
        theme.tokens.table_hover = hover.into();
        theme.secondary_hover = mix(secondary, hover, 0.5);
        theme.tokens.secondary_hover = theme.secondary_hover.into();
        theme.button_hover = mix(secondary, hover, 0.5);
        theme.tokens.button_hover = theme.button_hover.into();
        theme.button_active = mix(secondary, active, 0.5);
        theme.tokens.button_active = theme.button_active.into();
        theme.primary_hover = mix(theme.primary, foreground, 0.08);
        theme.tokens.primary_hover = theme.primary_hover.into();
        theme.primary_active = mix(theme.primary, foreground, 0.16);
        theme.tokens.primary_active = theme.primary_active.into();
        // Modal scrim: darken what is behind it. A light-mode scrim of the dark
        // strength reads as a blackout on a bright field, so light runs ~half.
        theme.overlay = gpui::black().opacity(if is_dark { 0.60 } else { 0.32 });
        theme.title_bar = sidebar;
        theme.tokens.title_bar = sidebar.into();
        theme.title_bar_border = semantic_color("sidebar-border", is_dark);
        theme.tokens.title_bar_border = theme.title_bar_border.into();
        if appearance.high_contrast {
            let foreground = theme.foreground;
            theme.border = foreground.alpha(if theme.is_dark() { 0.42 } else { 0.30 });
            theme.ring = foreground.alpha(0.72);
            theme.sidebar_border = theme.border;
            theme.title_bar_border = theme.border;
        }
        // Everything above maps the product's own roles. The rest of the framework
        // palette — switches, segmented tabs, outline buttons, scrollbars,
        // skeletons, selections — would otherwise keep the stock neutral colors
        // `Theme::change` loaded, which is why a themed window still showed grey
        // chrome. Complete it from the same variant. `Theme::update` then publishes
        // the result to the base layer that owns scrollbars, resize handles, and
        // text view defaults, and refreshes every window.
        vibex_ui::apply_component_palette(theme, &active_theme(model_mode(is_dark)));
        // A wallpaper is painted behind the workbench, so the container roles
        // have to let it through — after the palette bridge, which derives its
        // own container roles from the ones mapped above. The roles the catalog
        // owns rather than the framework have already faded, on the way through
        // `semantic_color`; setting the same alpha again lands on one color.
        if effective_backdrop.is_wallpaper() {
            vibex_ui::let_wallpaper_through(theme, is_dark);
            // Keep secondary floating surfaces at their fixed frosted-glass
            // legibility floor rather than dropping to the wallpaper raised
            // tier when frosted glass is enabled.
            if appearance.sidebar_frosted_glass {
                apply_semantic_popover_colors(theme, is_dark);
            }
        }
        // Unified modal entrance & exit motion: calm 220ms quintic ease-out
        // (quick start, long gentle settle, zero overshoot) with a subtle 6px
        // vertical lift.
        theme.motion.duration_normal = std::time::Duration::from_millis(220);
        theme.motion.easing_enter = gpui_base::Easing::cubic_bezier(0.22, 1.0, 0.36, 1.0)
            .expect("static dialog enter curve is valid");
        theme.motion.distance_short = gpui::rems(0.375);
    });
    if effective_backdrop.is_wallpaper() {
        restore_window_plate(cx);
    }
    apply_code_font_weight(appearance.code_font.weight, cx);
    apply_terminal_visuals(
        appearance.terminal_ligatures,
        appearance.terminal_opacity_percent,
        cx,
    );
}

/// Puts the window's own base plate back to the authored page color.
///
/// The framework paints each window's background from the legacy
/// `background` token, and it realigns that token to its color on every edit
/// that changes the color — so the fade above reaches the plate too. The plate
/// is restored after the pass has closed, because inside one the realignment
/// would simply run again: a translucent base plate would let whatever sits
/// behind the window show through it, and the surfaces painted over it would
/// no longer compose the color they were authored in.
fn restore_window_plate(cx: &mut App) {
    let authored = page_plate(Theme::global(cx).is_dark());
    Theme::global_mut(cx).tokens.background = authored.into();
}

/// Whether the main workbench window should expose OS window blur behind its
/// docked left sidebar.
///
/// When a custom wallpaper is active, the wallpaper layer owns the window's
/// backdrop (including a blurred frosted pass behind the sidebar), so the OS
/// window stays opaque to what sits behind Vibex.
pub fn sidebar_window_blur_active(appearance: &AppearanceUiState, has_wallpaper: bool) -> bool {
    appearance.sidebar_frosted_glass && !has_wallpaper
}

/// Platform window background appearance for the main workbench window.
///
/// Enables `WindowBackgroundAppearance::Blurred` on all desktop platforms when
/// frosted glass is active without a wallpaper:
/// - macOS: native `NSVisualEffectView` vibrancy behind the window
/// - Windows 11 22H2+: native DWM Acrylic (`DWMSBT_TRANSIENTWINDOW`)
/// - Linux Wayland: `ext-background-effect` / `kde-blur` where supported,
///   staying softly translucent on compositors without blur (e.g. GNOME)
/// - Linux X11: transparent visual with soft translucency
pub fn workbench_window_background(
    appearance: &AppearanceUiState,
    has_wallpaper: bool,
) -> gpui::WindowBackgroundAppearance {
    if sidebar_window_blur_active(appearance, has_wallpaper) {
        gpui::WindowBackgroundAppearance::Blurred
    } else if cfg!(target_os = "linux") {
        gpui::WindowBackgroundAppearance::Transparent
    } else {
        gpui::WindowBackgroundAppearance::Opaque
    }
}

/// Synchronizes the main workbench window's OS background appearance at
/// runtime (hot-toggleable on macOS, Windows, and Linux without recreating the
/// window).
pub fn apply_workbench_window_backdrop(
    appearance: &AppearanceUiState,
    has_wallpaper: bool,
    window: &mut Window,
) {
    set_sidebar_frosted_glass_active(appearance.sidebar_frosted_glass);
    window.set_background_appearance(workbench_window_background(appearance, has_wallpaper));
}

/// Recessed translucent glass track behind segmented controls (such as the
/// `Projects | Bots` switcher) over the frosted sidebar.
pub fn sidebar_frosted_track_surface(is_dark: bool) -> Hsla {
    if is_dark {
        gpui::black().opacity(0.24)
    } else {
        semantic_color_for(&active_theme(GpuiThemeMode::Light), "foreground").alpha(0.065)
    }
}

/// Elevated translucent glass fill for active tabs, active segmented thumbs,
/// and selected/pressed controls over the frosted sidebar.
pub fn sidebar_frosted_control_surface(is_dark: bool) -> Hsla {
    if is_dark {
        semantic_color_for(&active_theme(GpuiThemeMode::Dark), "foreground").alpha(0.14)
    } else {
        page_plate(false).alpha(0.68)
    }
}

/// Translucent hover wash for icon/toolbar buttons sitting on the frosted
/// sidebar.
pub fn sidebar_frosted_control_hover(is_dark: bool) -> Hsla {
    semantic_color_for(&active_theme(model_mode(is_dark)), "foreground").alpha(if is_dark {
        0.09
    } else {
        0.075
    })
}

/// Subtle specular hairline border for elevated glass pills and tracks on the
/// frosted sidebar.
pub fn sidebar_frosted_control_border(is_dark: bool) -> Hsla {
    semantic_color_for(&active_theme(model_mode(is_dark)), "foreground").alpha(if is_dark {
        0.13
    } else {
        0.10
    })
}

/// Translucent section header surface for grouped multi-instance headers over
/// the frosted sidebar.
pub fn sidebar_frosted_section_surface(is_dark: bool, is_focal: bool, hovered: bool) -> Hsla {
    let alpha = if hovered {
        if is_dark { 0.125 } else { 0.085 }
    } else if is_focal {
        if is_dark { 0.09 } else { 0.06 }
    } else if is_dark {
        0.055
    } else {
        0.035
    };
    semantic_color_for(&active_theme(model_mode(is_dark)), "foreground").alpha(alpha)
}

/// Translucent glass highlight for selected and move-selected session rows
/// over the frosted sidebar.
pub fn sidebar_frosted_selection_surface(is_dark: bool, move_selected: bool) -> Hsla {
    let alpha = match (is_dark, move_selected) {
        (true, false) => 0.12,
        (true, true) => 0.18,
        (false, false) => 0.09,
        (false, true) => 0.14,
    };
    semantic_color_for(&active_theme(model_mode(is_dark)), "foreground").alpha(alpha)
}

/// Surface fill for the docked inline left sidebar.
///
/// Keeps the standard theme sidebar fill when frosted glass is off. When
/// frosted glass is on, applies a calibrated translucent tint so native
/// vibrancy / Windows Acrylic / blurred wallpaper shines through while keeping
/// labels, icons, and badges crisp across light, dark, and high-contrast modes.
pub fn inline_sidebar_surface(
    appearance: &AppearanceUiState,
    has_wallpaper: bool,
    is_dark: bool,
) -> Hsla {
    if !appearance.sidebar_frosted_glass {
        return semantic_color("sidebar", is_dark);
    }
    let authored = semantic_color_for(&active_theme(model_mode(is_dark)), "sidebar");
    let percent = appearance.sidebar_frosted_glass_opacity_percent.clamp(
        SIDEBAR_FROSTED_GLASS_MIN_OPACITY_PERCENT,
        SIDEBAR_FROSTED_GLASS_MAX_OPACITY_PERCENT,
    );
    let base = f32::from(percent) / 100.0;
    let alpha = if appearance.high_contrast {
        let floor = if has_wallpaper {
            if is_dark { 0.78 } else { 0.74 }
        } else if is_dark {
            0.88
        } else {
            0.90
        };
        base.max(floor)
    } else {
        base
    };
    authored.alpha(alpha)
}

/// Window baseplate (`Desk`) fill used behind floating `Sheet` cards and
/// borderless chrome in `WorkspaceSurfaceStyle::FloatingSheets` mode.
///
/// When frosted glass is enabled, returns the same calibrated translucent glass
/// tint as [`inline_sidebar_surface`] so the left rail, left sidebar, top title
/// bar, and inter-sheet gutters share one continuous, seamless frosted glass
/// plane without double-compositing seams. When frosted glass is off, returns a
/// subtly recessed tonal plate derived from the theme's `sidebar` role so
/// elevated `Sheet` cards stand out cleanly in every light and dark palette.
pub fn desk_surface(appearance: &AppearanceUiState, has_wallpaper: bool, is_dark: bool) -> Hsla {
    if appearance.sidebar_frosted_glass {
        return inline_sidebar_surface(appearance, has_wallpaper, is_dark);
    }
    let sidebar = semantic_color("sidebar", is_dark);
    let page = semantic_color("background", is_dark);
    if (sidebar.l - page.l).abs() < 0.015 {
        let mut recessed = sidebar;
        recessed.l = if is_dark {
            (recessed.l - 0.022).max(0.02)
        } else {
            (recessed.l - 0.028).max(0.0)
        };
        recessed
    } else {
        sidebar
    }
}

/// Surface fill for the dedicated far-left vertical Activity Rail.
///
/// Offsets both tonal depth and frosted-glass opacity relative to the adjacent
/// left sidebar so the narrow icon strip reads as a distinct anchored edge in
/// both `FloatingSheets` and `Tiled` modes across light, dark, and frosted
/// glass palettes.
///
/// In `FloatingSheets` mode with frosted glass enabled, the window baseplate
/// (`desk_surface`) already paints the continuous translucent glass layer
/// underneath, so this returns a calibrated deepening overlay that composites
/// over `desk_surface` without losing glass translucency.
pub fn left_activity_rail_surface(
    appearance: &AppearanceUiState,
    has_wallpaper: bool,
    floating_sheets: bool,
    is_dark: bool,
) -> Hsla {
    let shift_lightness = |mut color: Hsla, dark_delta: f32, light_delta: f32| -> Hsla {
        if is_dark {
            color.l = if color.l >= 0.075 {
                (color.l - dark_delta).max(0.015)
            } else {
                (color.l + 0.035).min(0.14)
            };
        } else {
            color.l = (color.l - light_delta).max(0.0);
        }
        color
    };

    if floating_sheets {
        if appearance.sidebar_frosted_glass || has_wallpaper {
            let authored = semantic_color_for(&active_theme(model_mode(is_dark)), "sidebar");
            let tint = shift_lightness(authored, 0.025, 0.04);
            let overlay_alpha = if appearance.high_contrast {
                if is_dark { 0.24 } else { 0.22 }
            } else if is_dark {
                0.14
            } else {
                0.13
            };
            return tint.alpha(overlay_alpha);
        }
        let base = desk_surface(appearance, has_wallpaper, is_dark);
        return shift_lightness(base, 0.018, 0.024);
    }

    let mut rail = inline_sidebar_surface(appearance, has_wallpaper, is_dark);
    if appearance.sidebar_frosted_glass {
        rail = shift_lightness(rail, 0.016, 0.022);
        rail.a = (rail.a + 0.05).clamp(0.24, 0.96);
    } else {
        rail = shift_lightness(rail, 0.018, 0.024);
    }
    rail
}

/// Subtle right-edge divider separating the left Activity Rail from the
/// adjacent directory sidebar or floating sheet column.
pub fn left_activity_rail_border_color(
    appearance: &AppearanceUiState,
    floating_sheets: bool,
    is_dark: bool,
) -> Hsla {
    if floating_sheets || appearance.sidebar_frosted_glass {
        let fg = semantic_color_for(&active_theme(model_mode(is_dark)), "foreground");
        let alpha = if appearance.high_contrast {
            0.22
        } else if is_dark {
            0.06
        } else {
            0.065
        };
        return fg.alpha(alpha);
    }
    semantic_color("border", is_dark)
}

/// Subtle hairline separating title-bar window controls from adjacent toolbar
/// actions over a continuous frosted-glass or floating-sheet backdrop.
pub fn window_controls_divider_color(
    appearance: &AppearanceUiState,
    frosted: bool,
    is_dark: bool,
) -> Hsla {
    if frosted || appearance.surface_style.is_floating_sheets() {
        let fg = semantic_color_for(&active_theme(model_mode(is_dark)), "foreground");
        let alpha = if appearance.high_contrast {
            0.26
        } else if is_dark {
            0.10
        } else {
            0.11
        };
        return fg.alpha(alpha);
    }
    semantic_color("border", is_dark)
}

/// Elevated `Sheet` paper fill placed over the `Desk` baseplate in
/// `WorkspaceSurfaceStyle::FloatingSheets` mode.
///
/// Over a wallpaper, the `Desk` baseplate already paints the first translucent
/// layer across the window, so the `Sheet` adds a calibrated lift step rather
/// than compounding a second full base layer on top of it.
pub fn sheet_surface(is_dark: bool) -> Hsla {
    if wallpaper_backdrop() {
        let authored = semantic_color_for(&active_theme(model_mode(is_dark)), "background");
        let surfaces = vibex_ui::WallpaperSurfaces::for_appearance(is_dark);
        return authored.alpha(surfaces.sheet_lift);
    }
    semantic_color("background", is_dark)
}

/// Specular 1 px hairline border framing a floating `Sheet` card over the
/// `Desk` baseplate, brightening subtly when `focused` in a split workspace.
pub fn sheet_border_color(appearance: &AppearanceUiState, focused: bool, is_dark: bool) -> Hsla {
    let fg = semantic_color_for(&active_theme(model_mode(is_dark)), "foreground");
    if appearance.high_contrast {
        return fg.alpha(if focused { 0.62 } else { 0.34 });
    }
    let glass_rim = appearance.sidebar_frosted_glass || wallpaper_backdrop();
    let base = fg.alpha(match (is_dark, glass_rim) {
        (true, true) => 0.14,
        (false, true) => 0.11,
        (true, false) => 0.095,
        (false, false) => 0.085,
    });
    if focused {
        let primary = semantic_color("primary", is_dark);
        mix(base, primary.alpha(if is_dark { 0.56 } else { 0.46 }), 0.62)
    } else {
        base
    }
}

pub fn scaled_font_size(size: u16, window_scale_percent: u16) -> gpui::Pixels {
    px(f32::from(size) * f32::from(window_scale_percent) / 100.0)
}

/// Read a semantic token from the palette currently active for `dark`.
///
/// Most containers in the workbench are painted from the catalog directly rather
/// than from the framework's theme, so this is where a wallpaper reaches them:
/// a container role comes back with the alpha its tier takes, and every other
/// role — ink, lines, status colors, selection plates — is exactly what the
/// palette authored.
pub(crate) fn semantic_color(name: &str, dark: bool) -> Hsla {
    let color = semantic_color_for(&active_theme(model_mode(dark)), name);
    if name == "popover" && sidebar_frosted_glass_enabled() {
        return color.alpha(frosted_popover_opacity(dark, high_contrast_enabled()));
    }
    if wallpaper_backdrop() {
        return vibex_ui::wallpaper_surface(name, color, dark);
    }
    color
}

/// Read a semantic token from one specific theme, as that theme authored it.
///
/// Used by previews that must paint a palette other than the active one —
/// theme pickers above all, which show every candidate at once — and by the
/// paint-time path that applies the wallpaper policy itself.
pub fn semantic_color_for(theme: &ThemeDefinition, name: &str) -> Hsla {
    let token = catalog_token(theme, name)
        .unwrap_or_else(|| panic!("missing generated GPUI semantic token: {name}"));
    Hsla {
        a: token.alpha,
        ..gpui::rgb(token.rgb).into()
    }
}

/// Read a semantic token from the palette currently active for `dark`.
pub fn semantic_token(name: &str, dark: bool) -> Option<ThemeColorToken> {
    catalog_token(&active_theme(model_mode(dark)), name).cloned()
}

/// The authored page color at full opacity.
///
/// A wallpaper fades the theme's containers so the image shows through, which
/// leaves the global `background` translucent — and a window's own base plate
/// with it. This is the same color with its opacity back: the workbench paints
/// a wallpaper over it, so a `Contain` fit's letterbox lands on the page rather
/// than on nothing, and the veil [`wallpaper_veil`] dims an image with is mixed
/// from it.
pub fn page_plate(is_dark: bool) -> Hsla {
    semantic_color_for(&active_theme(model_mode(is_dark)), "background").alpha(1.0)
}

/// The veil painted over a wallpaper to keep the text above it legible.
///
/// Mixed from the page color rather than from black: in a light appearance the
/// veil is the theme's own light page color, so the ink that reads over it
/// keeps the contrast the palette was tuned for, and in a dark appearance it
/// darkens the image the same way.
pub fn wallpaper_veil(is_dark: bool, dim_percent: u16) -> Hsla {
    let alpha = f32::from(dim_percent.min(100)) / 100.0;
    page_plate(is_dark).alpha(alpha)
}

#[cfg(test)]
mod tests {
    use std::sync::{Mutex, MutexGuard};

    use super::*;

    /// Serializes the tests that move the process-wide appearance slots.
    ///
    /// `set_active_selection` writes process-wide atomics, so a test that
    /// points them at a named variant must not overlap the one that asserts an
    /// unset slot still resolves to the catalog default.
    static SLOT_LOCK: Mutex<()> = Mutex::new(());

    fn slot_guard() -> MutexGuard<'static, ()> {
        SLOT_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Puts the process-wide appearance slots back when a test moves them.
    ///
    /// Restoring on drop keeps the moved state from leaking even if an
    /// assertion fails partway through.
    struct SlotRestore {
        light: usize,
        dark: usize,
        wallpaper: bool,
        frosted_sidebar: bool,
        high_contrast: bool,
    }

    impl SlotRestore {
        fn capture() -> Self {
            Self {
                light: mode_slot(GpuiThemeMode::Light).load(Ordering::Relaxed),
                dark: mode_slot(GpuiThemeMode::Dark).load(Ordering::Relaxed),
                wallpaper: wallpaper_backdrop(),
                frosted_sidebar: sidebar_frosted_glass_enabled(),
                high_contrast: high_contrast_enabled(),
            }
        }
    }

    impl Drop for SlotRestore {
        fn drop(&mut self) {
            mode_slot(GpuiThemeMode::Light).store(self.light, Ordering::Relaxed);
            mode_slot(GpuiThemeMode::Dark).store(self.dark, Ordering::Relaxed);
            WALLPAPER.store(self.wallpaper, Ordering::Relaxed);
            SIDEBAR_FROSTED_GLASS.store(self.frosted_sidebar, Ordering::Relaxed);
            HIGH_CONTRAST.store(self.high_contrast, Ordering::Relaxed);
        }
    }

    /// Puts the native-appearance tag back when a test moves it.
    struct NativeAppearanceRestore(u8);

    impl NativeAppearanceRestore {
        fn capture() -> Self {
            Self(PINNED_NATIVE_APPEARANCE.load(Ordering::Relaxed))
        }
    }

    impl Drop for NativeAppearanceRestore {
        fn drop(&mut self) {
            PINNED_NATIVE_APPEARANCE.store(self.0, Ordering::Relaxed);
        }
    }

    /// AppKit paints the inactive traffic lights from the application's
    /// effective appearance, not from the pixels behind them: a light theme
    /// left on a dark Mac gets near-white inactive buttons over a light title
    /// bar, which reads as the buttons disappearing. The theme therefore has
    /// to state its own side, and only `System` may leave the choice to the
    /// platform.
    #[test]
    fn the_native_appearance_follows_the_theme_and_system_defers() {
        assert_eq!(
            pinned_native_appearance(ThemeMode::Light),
            Some(WindowAppearance::Light)
        );
        assert_eq!(
            pinned_native_appearance(ThemeMode::Dark),
            Some(WindowAppearance::Dark)
        );
        assert_eq!(
            pinned_native_appearance(ThemeMode::System),
            None,
            "System hands the window chrome back to the platform"
        );
    }

    /// Republishing the appearance it already published would post AppKit
    /// notifications that bring the appearance observer straight back around,
    /// so a frozen theme has to leave the tag alone — while `System` still
    /// reaches the platform once, because clearing an override is a change.
    #[gpui::test]
    fn pinning_the_native_appearance_is_idempotent(cx: &mut gpui::TestAppContext) {
        let _guard = slot_guard();
        let _restore = NativeAppearanceRestore::capture();
        PINNED_NATIVE_APPEARANCE.store(NATIVE_APPEARANCE_UNSET, Ordering::Relaxed);

        cx.update(|cx| pin_native_appearance(ThemeMode::Dark, cx));
        assert_eq!(
            PINNED_NATIVE_APPEARANCE.load(Ordering::Relaxed),
            native_appearance_tag(ThemeMode::Dark)
        );
        cx.update(|cx| pin_native_appearance(ThemeMode::Dark, cx));
        assert_eq!(
            PINNED_NATIVE_APPEARANCE.load(Ordering::Relaxed),
            native_appearance_tag(ThemeMode::Dark),
            "a repeated pass keeps the tag it already published"
        );

        cx.update(|cx| pin_native_appearance(ThemeMode::System, cx));
        assert_eq!(
            PINNED_NATIVE_APPEARANCE.load(Ordering::Relaxed),
            NATIVE_APPEARANCE_SYSTEM,
            "System still publishes the cleared override"
        );
    }

    /// The pin has to land before the mode is resolved: `sync_system_appearance`
    /// reads the window appearance, so an override left over from the previous
    /// theme would be read back as the system's own choice.
    #[test]
    fn the_native_appearance_is_pinned_before_the_mode_is_resolved() {
        let source = include_str!("theme.rs");
        let pass = source
            .split_once("pub fn apply_appearance(")
            .and_then(|(_, tail)| tail.split_once("\nfn restore_window_plate"))
            .map(|(body, _)| body)
            .expect("the appearance pass should remain inspectable");
        let pin = pass
            .find("pin_native_appearance(appearance.theme, cx);")
            .expect("the pass has to pin the native appearance");
        let system = pass
            .find("Theme::sync_system_appearance(window, cx)")
            .expect("the pass still resolves the system mode");
        assert!(
            pin < system,
            "the native appearance must be pinned before the mode is read"
        );
    }

    /// The caret is the one animation the appearance pass has to switch off
    /// for a reader who asked for less motion.
    ///
    /// Every input in the app draws it, including the kit's own, and the kit
    /// reads the policy from its theme global — so a pass that left the
    /// default in place would keep blinking after the setting said not to.
    /// That is also why it goes through `apply_appearance` rather than being
    /// read at paint time: the policy is copied to the base layer when the
    /// theme is written, not when the caret is drawn.
    #[gpui::test]
    fn reduced_motion_turns_the_caret_into_a_steady_line(cx: &mut gpui::TestAppContext) {
        let _guard = slot_guard();
        let _slots = SlotRestore::capture();
        cx.update(gpui_component::init);

        cx.update(|cx| {
            let quiet = AppearanceUiState {
                reduced_motion: true,
                ..Default::default()
            };
            apply_appearance(&quiet, Backdrop::Theme, None, cx);
            assert_eq!(
                Theme::global(cx).cursor_blink,
                gpui_base::input::CursorBlink::steady(),
                "the caret holds still when the reader asked for less motion"
            );
            assert_eq!(
                gpui_base::Theme::global(cx).cursor_blink,
                gpui_base::input::CursorBlink::steady(),
                "the base layer every input paints from gets the same policy"
            );

            let animated = AppearanceUiState::default();
            apply_appearance(&animated, Backdrop::Theme, None, cx);
            assert!(
                !Theme::global(cx).cursor_blink.is_steady(),
                "the default appearance keeps the caret blinking"
            );
            assert!(
                !gpui_base::Theme::global(cx).cursor_blink.is_steady(),
                "and the base layer follows it back"
            );
        });
    }

    /// A wallpaper is painted behind the workbench's surfaces, so the pass has
    /// to fade the theme's containers without touching the ink that reads over
    /// them — and the window's own plate stays the authored page color, because
    /// a translucent base plate would let the desktop behind the window show
    /// through it.
    ///
    /// Both appearances are covered because the alphas differ between them, and
    /// both paint paths are: the framework's theme roles and the catalog roles
    /// the workbench paints its cards and panels from.
    #[gpui::test]
    fn a_wallpaper_backdrop_fades_containers_and_keeps_the_window_plate_opaque(
        cx: &mut gpui::TestAppContext,
    ) {
        let _guard = slot_guard();
        let _slots = SlotRestore::capture();
        cx.update(gpui_component::init);

        for (mode, dark) in [(ThemeMode::Dark, true), (ThemeMode::Light, false)] {
            let appearance = AppearanceUiState {
                theme: mode,
                ..Default::default()
            };
            let surfaces = vibex_ui::WallpaperSurfaces::for_appearance(dark);
            let authored = semantic_color_for(&active_theme(model_mode(dark)), "background");
            let catalog = active_theme(model_mode(dark));

            cx.update(|cx| apply_appearance(&appearance, Backdrop::Theme, None, cx));
            cx.update(|cx| {
                let theme = Theme::global(cx);
                assert_eq!(
                    theme.background.a, authored.a,
                    "{mode:?}: without a wallpaper the page keeps the authored color"
                );
                assert_eq!(
                    semantic_color("card", dark).a,
                    semantic_color_for(&catalog, "card").a,
                    "{mode:?}: without a wallpaper a card keeps the authored color"
                );
            });

            cx.update(|cx| apply_appearance(&appearance, Backdrop::Wallpaper, None, cx));
            cx.update(|cx| {
                let theme = Theme::global(cx);
                assert_eq!(
                    theme.background.a, surfaces.base,
                    "{mode:?}: the page has to let the image through"
                );
                assert_eq!(theme.sidebar.a, surfaces.base);
                assert_eq!(theme.group_box.a, surfaces.raised);
                assert_eq!(
                    theme.scrollbar.a, 0.0,
                    "{mode:?}: a scrollbar track adds no color, so the pane it lies on shows through"
                );
                assert_eq!(
                    theme.foreground,
                    semantic_color_for(&catalog, "foreground"),
                    "{mode:?}: text keeps the authored ink"
                );
                assert_eq!(
                    theme.border,
                    semantic_color_for(&catalog, "border"),
                    "{mode:?}: borders keep the authored hairline"
                );

                // The catalog is the other paint path: a card, the composer,
                // and the right rail are painted from it, so they fade by the
                // same rule the framework roles do.
                let authored_alpha = |role: &str| semantic_color_for(&catalog, role).a;
                assert_eq!(
                    semantic_color("right-rail-surface", dark).a,
                    surfaces.base,
                    "{mode:?}: the right rail is chrome"
                );
                assert_eq!(
                    semantic_color("muted-foreground", dark).a,
                    authored_alpha("muted-foreground"),
                    "{mode:?}: ink is never a container"
                );
                assert_eq!(
                    semantic_color("card", dark).a,
                    surfaces.elevated,
                    "{mode:?}: focal card plates use the elevated glass tier"
                );
                assert_eq!(
                    semantic_color("composer-surface", dark).a,
                    surfaces.elevated,
                    "{mode:?}: composer uses the elevated glass tier"
                );
                assert_eq!(
                    sheet_surface(dark).a,
                    surfaces.sheet_lift,
                    "{mode:?}: floating sheet adds a calibrated lift step over the desk"
                );
                let rim = sheet_border_color(&appearance, false, dark);
                assert!(
                    (rim.a - if dark { 0.14 } else { 0.11 }).abs() < 1e-4,
                    "{mode:?}: floating sheet carries a crisp glass rim over a wallpaper"
                );

                assert_eq!(
                    page_plate(dark),
                    authored,
                    "{mode:?}: the plate the image sits on is the authored page color"
                );
                assert_eq!(wallpaper_veil(dark, 40).a, 0.4);
                assert_eq!(wallpaper_veil(dark, 400).a, 1.0);
                assert_eq!(
                    theme.tokens.background.color.a, authored.a,
                    "{mode:?}: the legacy plate the framework paints a window from must stay opaque"
                );
            });
        }
    }

    #[gpui::test]
    fn appearance_pass_completes_the_framework_palette(cx: &mut gpui::TestAppContext) {
        let _guard = slot_guard();
        let _slots = SlotRestore::capture();
        cx.update(gpui_component::init);
        for (mode, id) in [
            (ThemeMode::Light, "gruvbox-light"),
            (ThemeMode::Dark, "tokyo-night"),
        ] {
            let mut appearance = AppearanceUiState {
                theme: mode,
                ..Default::default()
            };
            appearance.theme_selection.select_light("gruvbox-light");
            appearance.theme_selection.select_dark("tokyo-night");
            cx.update(|cx| apply_appearance(&appearance, Backdrop::Theme, None, cx));

            // gpui-component resets its palette to the stock neutrals on every
            // `Theme::change`; the appearance pass has to fill the component
            // roles back in from the selected variant, or switches, segmented
            // tabs, and outline buttons paint the framework's greys. Read the
            // expectation from the named variant rather than the process-wide
            // selection slot, which parallel tests also move.
            let definition = vibex_ui::theme(id).expect("built-in theme");
            cx.update(|cx| {
                let theme = Theme::global(cx);
                for (name, expected, actual) in [
                    (
                        // The unchecked track is derived, not a role: the light
                        // module panel is `muted` itself, so a `muted` track
                        // would vanish into it.
                        "switch",
                        vibex_ui::switch_track_off(
                            semantic_color_for(&definition, "muted"),
                            semantic_color_for(&definition, "muted-foreground"),
                        ),
                        theme.tokens.switch.color,
                    ),
                    (
                        "tab_bar_segmented",
                        semantic_color_for(&definition, "secondary"),
                        theme.tokens.tab_bar_segmented.color,
                    ),
                    (
                        "button",
                        semantic_color_for(&definition, "secondary"),
                        theme.tokens.button.color,
                    ),
                    (
                        "danger",
                        semantic_color_for(&definition, "destructive"),
                        theme.tokens.danger.color,
                    ),
                    (
                        "caret",
                        semantic_color_for(&definition, "primary"),
                        theme.caret,
                    ),
                ] {
                    assert_eq!(actual, expected, "{mode:?}: {name} is not themed");
                }
            });
        }
    }

    #[test]
    fn window_scale_applies_to_interface_and_code_metrics() {
        assert_eq!(scaled_font_size(14, 100), px(14.0));
        assert_eq!(scaled_font_size(14, 150), px(21.0));
        assert_eq!(scaled_font_size(13, 75), px(9.75));
    }

    #[test]
    fn generated_tokens_keep_shared_source_identity_and_core_semantics() {
        assert_eq!(TOKEN_SOURCE_SHA256.len(), 64);
        assert_eq!(TOKEN_SCHEMA_VERSION, "vibex-design-tokens.v2");
        assert_eq!(TOKEN_PRODUCT_VISUAL_SOURCE, "apps/desktop");
        assert_eq!(TOKEN_SOURCE_PATH, "crates/vibex-ui/theme/tokens.json");

        // Assert against the catalog defaults directly rather than through the
        // process-wide active slot, so the expectations cannot depend on test
        // ordering.
        let light = default_theme(GpuiThemeMode::Light);
        let dark = default_theme(GpuiThemeMode::Dark);
        assert_eq!(catalog_token(&light, "background").unwrap().hex, "#ffffff");
        assert_eq!(catalog_token(&dark, "foreground").unwrap().hex, "#e5e5e5");
        assert_eq!(catalog_token(&dark, "border").unwrap().alpha, 0.1);
        for theme in [&light, &dark] {
            assert!(catalog_token(theme, "warning-foreground").is_some());
            assert!(theme.tokens.len() >= 40);
        }
    }

    #[test]
    fn an_unset_slot_paints_the_catalog_default() {
        let _guard = slot_guard();
        for mode in GpuiThemeMode::ALL {
            assert_eq!(active_theme(mode).id, default_theme(mode).id);
        }
    }

    #[test]
    fn selection_resolves_each_appearance_slot_independently() {
        let mut selection = ThemeSelection::default();
        assert_eq!(selection_index(&selection, GpuiThemeMode::Light), UNSET);
        assert_eq!(selection_index(&selection, GpuiThemeMode::Dark), UNSET);

        selection.select_light("gruvbox-light");
        selection.select_dark("nord");

        // Resolve through the catalog so the assertion does not depend on
        // catalog ordering.
        let light_index = vibex_ui::theme_index("gruvbox-light", GpuiThemeMode::Light);
        let dark_index = vibex_ui::theme_index("nord", GpuiThemeMode::Dark);
        assert_eq!(
            selection_index(&selection, GpuiThemeMode::Light),
            light_index.unwrap()
        );
        assert_eq!(
            selection_index(&selection, GpuiThemeMode::Dark),
            dark_index.unwrap()
        );

        // Changing one slot leaves the other alone.
        selection.select_light("solarized-light");
        assert_eq!(
            selection_index(&selection, GpuiThemeMode::Dark),
            dark_index.unwrap()
        );

        // A stale id, or one authored for the other appearance, falls back to
        // the default instead of adopting a mismatched palette.
        selection.select_light("removed-theme");
        selection.select_dark("vibex-light");
        assert_eq!(selection_index(&selection, GpuiThemeMode::Light), UNSET);
        assert_eq!(selection_index(&selection, GpuiThemeMode::Dark), UNSET);
    }

    #[test]
    fn state_washes_flip_tone_between_appearances() {
        for (is_dark, wash_channel, hover_alpha, active_alpha) in [
            (
                true,
                0.92_f32,
                HOVER_WASH_ALPHA_DARK,
                ACTIVE_WASH_ALPHA_DARK,
            ),
            (
                false,
                0.10_f32,
                HOVER_WASH_ALPHA_LIGHT,
                ACTIVE_WASH_ALPHA_LIGHT,
            ),
        ] {
            let hover = hover_wash(is_dark);
            assert_eq!(hover.l, wash_channel);
            assert!((hover.a - hover_alpha).abs() < 1e-6);
            let active = active_wash(is_dark);
            assert_eq!(active.l, wash_channel);
            assert!((active.a - active_alpha).abs() < 1e-6);
            assert!(active.a > hover.a);
        }
        assert!(hover_wash(false).a < hover_wash(true).a);
        assert!(active_wash(false).a < active_wash(true).a);
    }

    /// A folder tab is filled with the page color, so a strip plate that lands
    /// on the page would leave the selected tab indistinguishable from the
    /// strip it sits on. Every bundled theme has to separate the two, and the
    /// plate has to stay opaque so it reads the same over a card or over a
    /// wallpaper — which is why it is mixed from opaque roles rather than
    /// painted as a translucent wash.
    #[test]
    fn every_theme_separates_the_tab_strip_plate_from_the_page() {
        for theme in vibex_ui::themes_for(GpuiThemeMode::Light)
            .chain(vibex_ui::themes_for(GpuiThemeMode::Dark))
        {
            let page = semantic_color_for(&theme, "background");
            let muted = semantic_color_for(&theme, "muted");
            let plate = page.blend(muted.opacity(TAB_STRIP_PLATE_MIX));
            assert!(
                plate.a >= 1.0 - 1e-6,
                "{}: the tab strip plate is translucent",
                theme.name
            );
            assert!(
                (plate.l - page.l).abs() > 0.02,
                "{}: the tab strip plate sits on the page ({} vs {})",
                theme.name,
                plate.l,
                page.l
            );
        }
    }

    /// A module is an opaque plate, and the tile that lands on it is one step
    /// apart from it.
    ///
    /// Modules nest, so a translucent fill compounds wherever a tile overlaps
    /// its section and the same card reads as a different tone. Solid, the
    /// tone is one value at any depth — and because it is solid, the nested
    /// tile has to take a different role rather than the same one twice.
    #[test]
    fn module_fills_stay_opaque_and_nested_tiles_step_off_them() {
        let _guard = slot_guard();
        let _slots = SlotRestore::capture();
        // Both slots at the product default, so the helpers read the palette
        // this ships with rather than whatever a sibling test left behind.
        set_active_selection(&ThemeSelection::default());
        for mode in GpuiThemeMode::ALL {
            let is_dark = mode.is_dark();
            let module = module_surface(is_dark);
            let tile = module_tile_surface(is_dark);
            assert_eq!(module.a, 1.0, "{mode:?}: a module plate is a solid fill");
            assert_eq!(tile.a, 1.0, "{mode:?}: a tile on a module is a solid fill");
            assert!(
                (tile.l - module.l).abs() > 0.01,
                "{mode:?}: the tile ({} ) and its module ({}) are one color",
                tile.l,
                module.l
            );
            // The tile is the raised one: it lifts off the module in both
            // appearances, toward the page in light and toward the ink in dark.
            assert!(
                tile.l > module.l,
                "{mode:?}: the tile must sit above its module"
            );
        }
    }

    #[test]
    fn shared_highlight_tokens_preserve_the_locked_component_defaults() {
        // This reads the same process-wide slots as
        // `an_unset_slot_paints_the_catalog_default`, so it needs the same
        // guard: a test that points them at a named variant would otherwise
        // make the locked defaults look like that variant's block.
        let _guard = slot_guard();
        let light_theme = shared_highlight_theme(GpuiThemeMode::Light);
        let light = &light_theme.style;
        assert_ne!(
            *light,
            HighlightTheme::default_light().style,
            "vibex-light uses Vibex's modern syntax palette rather than gpui-component's legacy TextMate colors"
        );
        let fg = light.editor_foreground.expect("light editor foreground");
        assert!(
            fg.l > 0.10 && fg.l < 0.25,
            "light editor foreground should be soft charcoal rather than pure black: {fg:?}"
        );
        let comment = light
            .syntax
            .comment
            .and_then(|s| gpui::HighlightStyle::from(s).color)
            .expect("light comment color");
        assert!(
            comment.s < 0.20,
            "light comments should stay muted neutral rather than saturated blue: {comment:?}"
        );
        assert!(
            light
                .syntax
                .keyword
                .and_then(|s| gpui::HighlightStyle::from(s).color)
                .is_some()
        );
        assert!(
            light
                .syntax
                .function
                .and_then(|s| gpui::HighlightStyle::from(s).color)
                .is_some()
        );
        assert!(
            light
                .syntax
                .string
                .and_then(|s| gpui::HighlightStyle::from(s).color)
                .is_some()
        );
        assert!(
            light
                .syntax
                .type_
                .and_then(|s| gpui::HighlightStyle::from(s).color)
                .is_some()
        );
        assert_eq!(
            shared_highlight_theme(GpuiThemeMode::Dark).style,
            HighlightTheme::default_dark().style
        );
    }

    #[test]
    fn semantic_popover_colors_cover_custom_and_component_menu_paths() {
        let _guard = slot_guard();
        let _slots = SlotRestore::capture();
        for is_dark in [false, true] {
            let mut theme = Theme::default();
            apply_semantic_popover_colors(&mut theme, is_dark);

            let expected_background = semantic_color("popover", is_dark);
            assert_eq!(theme.popover, expected_background);
            assert_eq!(theme.tokens.popover.color, expected_background);
            let expected_foreground = semantic_color("popover-foreground", is_dark);
            assert_eq!(theme.popover_foreground, expected_foreground);
            assert_eq!(theme.tokens.popover_foreground.color, expected_foreground);
        }
    }

    #[test]
    fn semantic_highlight_colors_cover_component_and_custom_paths() {
        for is_dark in [false, true] {
            let mut theme = Theme::default();
            apply_semantic_highlight_colors(&mut theme, is_dark);

            let expected_accent = semantic_color("accent", is_dark);
            assert_eq!(theme.accent, expected_accent);
            assert_eq!(theme.tokens.accent.color, expected_accent);
            let expected_accent_foreground = semantic_color("accent-foreground", is_dark);
            assert_eq!(theme.accent_foreground, expected_accent_foreground);
            assert_eq!(
                theme.tokens.accent_foreground.color,
                expected_accent_foreground
            );

            let expected_sidebar_accent = semantic_color("sidebar-accent", is_dark);
            assert_eq!(theme.sidebar_accent, expected_sidebar_accent);
            assert_eq!(theme.tokens.sidebar_accent.color, expected_sidebar_accent);
            let expected_sidebar_foreground = semantic_color("sidebar-accent-foreground", is_dark);
            assert_eq!(theme.sidebar_accent_foreground, expected_sidebar_foreground);
            assert_eq!(
                theme.tokens.sidebar_accent_foreground.color,
                expected_sidebar_foreground
            );
        }
    }

    /// The default code font has to be a family the process loaded, and it has
    /// to be monospaced.
    ///
    /// Both halves are load-bearing. GPUI panics on a family it cannot resolve,
    /// and its fallback cascade ends on a proportional face — which a terminal
    /// lays out in whole cells and cannot use. Linux is where this went wrong
    /// before: the default named `DejaVu Sans Mono`, the bounded database does
    /// not carry it, and the substitution that followed was the bundled sans
    /// face.
    #[test]
    fn the_default_code_font_is_the_bundled_monospace_face() {
        let default = default_mono_font_family();
        assert_ne!(
            default.as_ref(),
            crate::assets::BUNDLED_SANS_FAMILY,
            "the default code font is the proportional interface face"
        );
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        assert_eq!(
            default.as_ref(),
            crate::assets::BUNDLED_CODE_FAMILY,
            "the Linux default code font must be the bundled monospace face, \
             the only monospace family the bounded database carries"
        );
        // The generic alias the UI resolves through the bounded text system and
        // the family the theme publishes are two names for one face.
        #[cfg(target_os = "linux")]
        assert_eq!(
            crate::platform::bounded_text::bundled_code_family(),
            default.as_ref()
        );
    }

    #[test]
    fn system_ui_selection_resolves_to_virtual_system_font() {
        assert_eq!(
            resolve_interface_font_family_with(None, false, &[]).as_ref(),
            SYSTEM_UI_FONT_FAMILY
        );
        assert_eq!(
            resolve_interface_font_family_with(Some("   "), true, &[]).as_ref(),
            SYSTEM_UI_FONT_FAMILY
        );
    }

    #[test]
    fn windows_upgrade_fallback_maps_missing_inter_variable_to_system_ui() {
        let stock_windows = vec!["Segoe UI".to_string(), "Microsoft YaHei UI".to_string()];
        assert_eq!(
            effective_interface_font_selection_with(Some("Inter Variable"), true, &stock_windows),
            None
        );
        assert_eq!(
            resolve_interface_font_family_with(Some("Inter Variable"), true, &stock_windows)
                .as_ref(),
            SYSTEM_UI_FONT_FAMILY
        );
        // Explicit user-selected Windows fonts remain untouched.
        assert_eq!(
            resolve_interface_font_family_with(Some("Segoe UI"), true, &stock_windows).as_ref(),
            "Segoe UI"
        );

        // If a Windows user manually installed Inter Variable (TTF), respect it.
        let with_installed_inter = vec!["Segoe UI".to_string(), "Inter Variable".to_string()];
        assert_eq!(
            effective_interface_font_selection_with(
                Some("Inter Variable"),
                true,
                &with_installed_inter
            ),
            Some("Inter Variable")
        );
        assert_eq!(
            resolve_interface_font_family_with(Some("Inter Variable"), true, &with_installed_inter)
                .as_ref(),
            "Inter Variable"
        );

        // Non-Windows platforms keep bundled Inter Variable unconditionally.
        assert_eq!(
            resolve_interface_font_family_with(Some("Inter Variable"), false, &[]).as_ref(),
            "Inter Variable"
        );
    }

    #[test]
    fn sidebar_frosted_glass_policy_covers_os_blur_and_wallpaper_modes() {
        let mut appearance = AppearanceUiState::default();
        assert!(appearance.sidebar_frosted_glass);
        assert!(sidebar_window_blur_active(&appearance, false));
        assert_eq!(
            workbench_window_background(&appearance, false),
            gpui::WindowBackgroundAppearance::Blurred
        );
        // Custom wallpaper keeps the window opaque to the desktop behind it
        // while the sidebar renders over a blurred wallpaper layer instead.
        assert!(!sidebar_window_blur_active(&appearance, true));
        assert_ne!(
            workbench_window_background(&appearance, true),
            gpui::WindowBackgroundAppearance::Blurred
        );

        let dark_os = inline_sidebar_surface(&appearance, false, true);
        let light_os = inline_sidebar_surface(&appearance, false, false);
        assert!((dark_os.a - 0.65).abs() < 0.001);
        assert!((light_os.a - 0.65).abs() < 0.001);

        appearance.sidebar_frosted_glass_opacity_percent = 30;
        let low_dark = inline_sidebar_surface(&appearance, false, true);
        let low_wp = inline_sidebar_surface(&appearance, true, true);
        assert!((low_dark.a - 0.30).abs() < 0.001);
        assert!((low_wp.a - 0.30).abs() < 0.001);

        appearance.sidebar_frosted_glass_opacity_percent = 90;
        assert!((inline_sidebar_surface(&appearance, false, false).a - 0.90).abs() < 0.001);

        // Out-of-range values clamp cleanly to the supported bounds.
        appearance.sidebar_frosted_glass_opacity_percent = 5;
        assert!((inline_sidebar_surface(&appearance, false, true).a - 0.20).abs() < 0.001);
        appearance.sidebar_frosted_glass_opacity_percent = 120;
        assert!((inline_sidebar_surface(&appearance, false, true).a - 0.95).abs() < 0.001);

        appearance.sidebar_frosted_glass_opacity_percent = 40;
        appearance.high_contrast = true;
        assert!(inline_sidebar_surface(&appearance, false, true).a >= 0.88);
        assert!(inline_sidebar_surface(&appearance, false, false).a >= 0.90);
        assert!(inline_sidebar_surface(&appearance, true, true).a >= 0.78);

        appearance.sidebar_frosted_glass = false;
        assert!(!sidebar_window_blur_active(&appearance, false));
        assert!(!sidebar_window_blur_active(&appearance, true));

        // Frosted sidebar controls stay genuinely translucent in both modes so
        // the underlying blur/wallpaper remains visible through tabs & pills.
        for is_dark in [true, false] {
            assert!(sidebar_frosted_track_surface(is_dark).a < 0.4);
            assert!(sidebar_frosted_control_surface(is_dark).a < 0.8);
            assert!(sidebar_frosted_control_hover(is_dark).a < 0.2);
            assert!(sidebar_frosted_control_border(is_dark).a < 0.25);
            assert!(
                sidebar_frosted_selection_surface(is_dark, true).a
                    > sidebar_frosted_selection_surface(is_dark, false).a
            );
            assert!(
                sidebar_frosted_section_surface(is_dark, true, true).a
                    > sidebar_frosted_section_surface(is_dark, true, false).a
            );
        }

        // Left activity rail separates from the adjacent sidebar in both
        // color depth and frosted opacity across FloatingSheets and Tiled modes.
        let frosted = AppearanceUiState::default();
        for is_dark in [true, false] {
            let tiled_sidebar = inline_sidebar_surface(&frosted, false, is_dark);
            let tiled_rail = left_activity_rail_surface(&frosted, false, false, is_dark);
            assert!(tiled_rail.a > tiled_sidebar.a && tiled_rail.a - tiled_sidebar.a <= 0.06);
            assert!((tiled_rail.l - tiled_sidebar.l).abs() > 0.01);

            let floating_overlay = left_activity_rail_surface(&frosted, false, true, is_dark);
            assert!(floating_overlay.a > 0.08 && floating_overlay.a < 0.25);
            assert!((floating_overlay.l - tiled_sidebar.l).abs() > 0.01);

            let soft_border = left_activity_rail_border_color(&frosted, true, is_dark);
            assert!(soft_border.a > 0.03 && soft_border.a < 0.12);

            let controls_divider = window_controls_divider_color(&frosted, true, is_dark);
            assert!(controls_divider.a > 0.06 && controls_divider.a < 0.16);
        }

        let high_contrast = AppearanceUiState {
            high_contrast: true,
            ..Default::default()
        };
        for is_dark in [true, false] {
            let hc_divider = window_controls_divider_color(&high_contrast, true, is_dark);
            assert!(hc_divider.a > 0.20 && hc_divider.a < 0.35);
        }
    }

    #[gpui::test]
    fn frosted_secondary_surfaces_keep_fixed_legible_opacity(cx: &mut gpui::TestAppContext) {
        let _guard = slot_guard();
        let _slots = SlotRestore::capture();
        let _native = NativeAppearanceRestore::capture();
        cx.update(gpui_component::init);

        for (mode, is_dark, expected_alpha, expected_hc_alpha, expected_floating_alpha) in [
            (
                ThemeMode::Dark,
                true,
                FROSTED_POPOVER_OPACITY_DARK,
                FROSTED_POPOVER_OPACITY_HIGH_CONTRAST_DARK,
                FROSTED_FLOATING_SIDEBAR_OPACITY_DARK,
            ),
            (
                ThemeMode::Light,
                false,
                FROSTED_POPOVER_OPACITY_LIGHT,
                FROSTED_POPOVER_OPACITY_HIGH_CONTRAST_LIGHT,
                FROSTED_FLOATING_SIDEBAR_OPACITY_LIGHT,
            ),
        ] {
            // Even when the user drops the sidebar frosted slider all the way
            // down (20%) or raises it (95%), secondary overlays keep their
            // fixed calibrated frosted density so text stays legible.
            for sidebar_opacity in [20_u16, 65_u16, 95_u16] {
                let appearance = AppearanceUiState {
                    theme: mode,
                    sidebar_frosted_glass: true,
                    sidebar_frosted_glass_opacity_percent: sidebar_opacity,
                    high_contrast: false,
                    ..Default::default()
                };
                cx.update(|cx| apply_appearance(&appearance, Backdrop::Theme, None, cx));
                cx.update(|cx| {
                    let theme = Theme::global(cx);
                    assert!(
                        (theme.popover.a - expected_alpha).abs() < 1e-4,
                        "{mode:?} sidebar={sidebar_opacity}%: theme.popover.a={} expected={expected_alpha}",
                        theme.popover.a
                    );
                    assert!(
                        (theme.tokens.popover.color.a - expected_alpha).abs() < 1e-4,
                        "{mode:?} sidebar={sidebar_opacity}%: theme.tokens.popover must match"
                    );
                    assert!(
                        (semantic_color("popover", is_dark).a - expected_alpha).abs() < 1e-4,
                        "{mode:?}: semantic_color(popover) must match fixed frosted density"
                    );
                    assert!(
                        (popover_surface(&appearance, is_dark).a - expected_alpha).abs() < 1e-4
                    );
                    assert!(
                        (settings_popover_surface(is_dark).a - expected_alpha).abs() < 1e-4
                    );
                    assert!(
                        (floating_sidebar_surface(&appearance, is_dark).a
                            - expected_floating_alpha)
                            .abs()
                            < 1e-4
                    );
                    // Foreground text on popovers always stays full opacity.
                    assert_eq!(theme.popover_foreground.a, 1.0);
                    // High-coverage glass blocks underlying text ghosting while
                    // staying below 0.99 so frosted inner chrome stays active.
                    assert!(theme.popover.a >= 0.96 && theme.popover.a < 0.99);
                    let border = popover_border_color(theme);
                    assert!(border.a > 0.10 && border.a < 0.16);
                });
            }

            // Wallpaper mode with frosted glass on preserves the fixed
            // legibility floor rather than dropping to wallpaper's lower alpha.
            let frosted_wp = AppearanceUiState {
                theme: mode,
                sidebar_frosted_glass: true,
                sidebar_frosted_glass_opacity_percent: 25,
                high_contrast: false,
                ..Default::default()
            };
            cx.update(|cx| apply_appearance(&frosted_wp, Backdrop::Wallpaper, None, cx));
            cx.update(|cx| {
                let theme = Theme::global(cx);
                assert!(
                    (theme.popover.a - expected_alpha).abs() < 1e-4,
                    "{mode:?}: frosted popover over wallpaper keeps fixed readable alpha"
                );
            });

            // High-contrast raises the fixed secondary density floor.
            let hc = AppearanceUiState {
                theme: mode,
                sidebar_frosted_glass: true,
                sidebar_frosted_glass_opacity_percent: 20,
                high_contrast: true,
                ..Default::default()
            };
            cx.update(|cx| apply_appearance(&hc, Backdrop::Theme, None, cx));
            cx.update(|cx| {
                let theme = Theme::global(cx);
                assert!(
                    (theme.popover.a - expected_hc_alpha).abs() < 1e-4,
                    "{mode:?}: high-contrast frosted popover must use elevated density"
                );
            });

            // Disabling frosted glass restores opaque popovers cleanly.
            let solid = AppearanceUiState {
                theme: mode,
                sidebar_frosted_glass: false,
                ..Default::default()
            };
            cx.update(|cx| apply_appearance(&solid, Backdrop::Theme, None, cx));
            cx.update(|cx| {
                let theme = Theme::global(cx);
                assert_eq!(theme.popover.a, 1.0);
                assert_eq!(theme.tokens.popover.color.a, 1.0);
                assert_eq!(settings_popover_surface(is_dark).a, 1.0);
                assert_eq!(floating_sidebar_surface(&solid, is_dark).a, 1.0);
            });
        }
    }

    #[gpui::test]
    fn system_theme_without_window_preserves_resolved_dark_mode(cx: &mut gpui::TestAppContext) {
        let _guard = slot_guard();
        let _slots = SlotRestore::capture();
        let _native = NativeAppearanceRestore::capture();
        cx.update(gpui_component::init);

        cx.update(|cx| {
            Theme::change(ComponentThemeMode::Dark, None, cx);
            assert!(Theme::global(cx).is_dark());

            let system_appearance = AppearanceUiState {
                theme: ThemeMode::System,
                ..Default::default()
            };
            apply_appearance(&system_appearance, Backdrop::Theme, None, cx);
            assert!(
                Theme::global(cx).is_dark(),
                "background system-mode reapply without a window must not flip Dark to Light"
            );
        });
    }

    #[gpui::test]
    fn plugin_theme_wallpaper_activates_and_reverts_backdrop_cleanly(
        cx: &mut gpui::TestAppContext,
    ) {
        let _guard = slot_guard();
        let _slots = SlotRestore::capture();
        let _native = NativeAppearanceRestore::capture();
        cx.update(gpui_component::init);

        let dir = tempfile::tempdir().unwrap();
        let wp_path = dir.path().join("wp.png");
        std::fs::write(&wp_path, b"fake-png").unwrap();

        let (compiled, errs) = vibex_ui::load_plugin_themes_str(
            "vibex-ai.wp-test",
            "wp-test",
            "0.1.0",
            r##"{"schemaVersion":"vibex-theme-file.v1","themes":[{"id":"pine-dark","name":"Pine Dark","mode":"dark","semanticColors":{"background":"#0d1612","foreground":"#f4efe4"}}]}"##,
        )
        .unwrap();
        assert!(errs.is_empty());

        let contrib = vibex_core::PluginThemeContribution {
            path: "themes/pine.json".to_owned(),
            wallpaper: Some(vibex_core::PluginThemeWallpaper {
                dark: Some("wp.png".to_owned()),
                dim_percent: Some(50),
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut visuals = crate::plugin_theme_visuals::ThemeVisualsRegistry::default();
        crate::plugin_theme_visuals::collect_visuals_for_source(
            &mut visuals,
            dir.path(),
            &contrib,
            &compiled,
        );
        let _ = vibex_ui::reload_dynamic_themes(Vec::new(), compiled);
        crate::plugin_theme_visuals::replace_all_visuals(visuals);

        let mut appearance = AppearanceUiState {
            theme: ThemeMode::Dark,
            ..Default::default()
        };
        appearance.theme_selection.select_dark("wp-test--pine-dark");

        cx.update(|cx| {
            apply_appearance(&appearance, Backdrop::Theme, None, cx);
            assert!(
                wallpaper_backdrop(),
                "plugin wallpaper must activate wallpaper backdrop even without a personal wallpaper"
            );
            let theme = Theme::global(cx);
            assert!(
                theme.background.a < 1.0,
                "page container should fade to reveal the plugin wallpaper"
            );
            assert_eq!(
                theme.tokens.background.color.a, 1.0,
                "window base plate must stay opaque via restore_window_plate"
            );
        });

        // Clearing plugin visuals and reapplying saved Backdrop::Theme must
        // restore opaque surfaces immediately without lingering translucency.
        crate::plugin_theme_visuals::replace_all_visuals(
            crate::plugin_theme_visuals::ThemeVisualsRegistry::default(),
        );
        let _ = vibex_ui::reload_dynamic_themes(Vec::new(), Vec::new());

        cx.update(|cx| {
            reapply_installed_themes(dir.path(), None, cx);
            assert!(
                !wallpaper_backdrop(),
                "uninstalling the wallpaper plugin must clear wallpaper backdrop"
            );
            assert_eq!(
                Theme::global(cx).background.a,
                1.0,
                "page background must return to full opacity after plugin uninstall"
            );
        });
    }

    #[gpui::test]
    fn preview_live_plugin_theme_activates_full_v2_visuals_and_reverts_cleanly(
        cx: &mut gpui::TestAppContext,
    ) {
        let _guard = slot_guard();
        let _slots = SlotRestore::capture();
        cx.update(gpui_component::init);

        let home = tempfile::tempdir().unwrap();
        let preview_assets = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(preview_assets.path().join("assets/icons")).unwrap();
        std::fs::write(
            preview_assets.path().join("assets/wallpaper-dark.jpg"),
            b"fake-dark-wp",
        )
        .unwrap();
        std::fs::write(
            preview_assets.path().join("assets/hat.png"),
            b"\x89PNG\r\n\x1a\nfake-hat",
        )
        .unwrap();
        let svg_bytes =
            b"<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 16 16\"><circle cx=\"8\" cy=\"8\" r=\"5\"/></svg>";
        std::fs::write(
            preview_assets.path().join("assets/icons/send.svg"),
            svg_bytes,
        )
        .unwrap();

        let theme_json = r##"{
            "schemaVersion": "vibex-theme-file.v1",
            "themes": [
                {
                    "id": "holiday-dark",
                    "name": "Holiday Dark",
                    "mode": "dark",
                    "semanticColors": {
                        "background": "#0d1612",
                        "foreground": "#f4efe4",
                        "primary": "#d64545"
                    }
                },
                {
                    "id": "holiday-light",
                    "name": "Holiday Light",
                    "mode": "light",
                    "semanticColors": {
                        "background": "#fcf9f2",
                        "foreground": "#1a261f",
                        "primary": "#b91c1c"
                    }
                }
            ]
        }"##;
        let contrib = vibex_core::PluginThemeContribution {
            path: "themes/holiday.json".to_owned(),
            wallpaper: Some(vibex_core::PluginThemeWallpaper {
                dark: Some("assets/wallpaper-dark.jpg".to_owned()),
                dim_percent: Some(36),
                ..Default::default()
            }),
            icon_overrides: std::collections::BTreeMap::from([(
                "composer_send".to_owned(),
                "assets/icons/send.svg".to_owned(),
            )]),
            decorations: vec![vibex_core::PluginThemeDecoration {
                slot: vibex_core::PluginThemeDecorationSlot::ComposerTopLeft,
                asset: "assets/hat.png".to_owned(),
                width: 48.0,
                height: 44.0,
                offset_x: -10.0,
                offset_y: -20.0,
                opacity: Some(0.95),
                mode: None,
            }],
            effects: Some(vibex_core::PluginThemeEffects {
                composer_border: Some(vibex_core::PluginComposerBorderEffect {
                    kind: "festive_shimmer".to_owned(),
                    colors: vec!["#c7343a".to_owned(), "#e6b85c".to_owned()],
                    intensity: Some(0.78),
                    animated: true,
                }),
                ambient: Some(vibex_core::PluginAmbientEffect {
                    kind: "snowfall".to_owned(),
                    colors: vec!["#ffffff".to_owned()],
                    density: Some(0.55),
                    speed: Some(0.8),
                    opacity: Some(0.45),
                }),
            }),
        };

        let saved_appearance = AppearanceUiState {
            theme: ThemeMode::Dark,
            ..Default::default()
        };
        let plugin_id = vibex_core::PluginId::parse("acme.holiday-preview").unwrap();

        cx.update(|cx| {
            apply_appearance(&saved_appearance, Backdrop::Theme, None, cx);
            assert!(!has_live_plugin_theme_preview());
            assert!(!wallpaper_backdrop());

            let (light_id, dark_id) = preview_live_plugin_theme(
                home.path(),
                &plugin_id,
                "holiday-preview",
                "holiday-preview--holiday-dark",
                theme_json,
                Some((Some(preview_assets.path()), &contrib)),
                None,
                cx,
            )
            .expect("live theme v2 preview should succeed");
            assert_eq!(light_id, "holiday-preview--holiday-light");
            assert_eq!(dark_id, "holiday-preview--holiday-dark");
            assert!(has_live_plugin_theme_preview());
            assert!(
                wallpaper_backdrop(),
                "uninstalled Theme Pack v2 live try-on must activate wallpaper backdrop"
            );
            assert!(
                Theme::global(cx).background.a < 1.0,
                "page background should fade to show the preview wallpaper"
            );
            let (wp_path, _) = crate::plugin_theme_visuals::active_wallpaper(true)
                .expect("preview wallpaper must resolve for dark mode");
            assert!(wp_path.ends_with("assets/wallpaper-dark.jpg"));
            let icon_key = crate::plugin_theme_visuals::themed_icon_path("composer_send", true)
                .expect("preview icon override must resolve");
            assert_eq!(
                crate::plugin_theme_visuals::load_dynamic_asset(&icon_key).as_deref(),
                Some(svg_bytes.as_slice())
            );
            assert!(crate::plugin_theme_visuals::composer_glow_shadows(true, true).is_some());
            assert_eq!(
                crate::plugin_theme_visuals::render_composer_decorations(true).len(),
                1
            );

            revert_live_plugin_theme_preview(home.path(), None, cx);
            assert!(!has_live_plugin_theme_preview());
            assert!(!wallpaper_backdrop());
            assert_eq!(Theme::global(cx).background.a, 1.0);
            assert!(crate::plugin_theme_visuals::active_wallpaper(true).is_none());
            assert!(crate::plugin_theme_visuals::themed_icon_path("composer_send", true).is_none());
            assert!(crate::plugin_theme_visuals::composer_glow_shadows(true, true).is_none());
        });
    }

    #[gpui::test]
    fn preview_live_plugin_theme_from_dir_tracks_progressive_edits_and_ignores_broken_mid_edit(
        cx: &mut gpui::TestAppContext,
    ) {
        let _guard = slot_guard();
        let _slots = SlotRestore::capture();
        cx.update(gpui_component::init);

        let base = std::env::var_os("HOME")
            .map(|h| std::path::PathBuf::from(h).join("tmp"))
            .filter(|p| p.is_dir() || std::fs::create_dir_all(p).is_ok())
            .unwrap_or_else(std::env::temp_dir);
        let root = tempfile::Builder::new()
            .prefix("vibex-theme-progressive-")
            .tempdir_in(base)
            .unwrap();
        let home = root.path().join("home");
        let plugin_dir = root.path().join("my-custom-theme");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(plugin_dir.join("themes")).unwrap();
        std::fs::create_dir_all(plugin_dir.join("assets")).unwrap();

        let starter_json = r##"{
            "schemaVersion": "vibex-theme-file.v1",
            "themes": [
                {
                    "id": "my-custom-theme-light",
                    "name": "Starter Light",
                    "mode": "light",
                    "semanticColors": { "background": "#f8f9fb", "foreground": "#111827", "primary": "#1d4ed8" }
                },
                {
                    "id": "my-custom-theme-dark",
                    "name": "Starter Dark",
                    "mode": "dark",
                    "semanticColors": { "background": "#0f141c", "foreground": "#f3f6fc", "primary": "#60a5fa" }
                }
            ]
        }"##;
        std::fs::write(plugin_dir.join("themes/my-custom-theme.json"), starter_json).unwrap();
        let manifest_v1: vibex_core::PluginManifest = serde_json::from_value(serde_json::json!({
            "schemaVersion": "vibex-plugin.v1",
            "id": "local.my-custom-theme",
            "slug": "my-custom-theme",
            "name": "My Custom Theme",
            "version": "0.1.0",
            "minVibexVersion": "0.2.0",
            "publisher": "local",
            "license": "MIT",
            "description": "starter",
            "category": "theme",
            "contributes": { "themes": [{ "path": "themes/my-custom-theme.json" }] },
            "capabilities": { "theme": ["provide"] }
        }))
        .unwrap();

        let saved_appearance = AppearanceUiState {
            theme: ThemeMode::Dark,
            ..Default::default()
        };
        let plugin_id = manifest_v1.id.clone();

        cx.update(|cx| {
            apply_appearance(&saved_appearance, Backdrop::Theme, None, cx);
            let before_pair = current_displayed_theme_pair();

            // Holding the pre-send theme pair keeps Vibex visually unchanged.
            reload_installed_themes_keeping_active_pair(
                &home,
                &before_pair.0,
                &before_pair.1,
                None,
                cx,
            );
            assert_eq!(current_displayed_theme_pair(), before_pair);
            assert!(!has_live_plugin_theme_preview());

            // Step 1: AI starts -> starter template applies live.
            let (light1, dark1) = preview_live_plugin_theme_from_dir(
                &home,
                &plugin_id,
                "my-custom-theme",
                &plugin_dir,
                &manifest_v1,
                None,
                cx,
            )
            .expect("starter template preview");
            assert_eq!(light1.as_deref(), Some("my-custom-theme--my-custom-theme-light"));
            assert_eq!(dark1.as_deref(), Some("my-custom-theme--my-custom-theme-dark"));
            assert_eq!(active_theme(GpuiThemeMode::Dark).id.as_ref(), "my-custom-theme--my-custom-theme-dark");

            // Step 2: AI renames theme IDs + adds Theme Pack v2 wallpaper & SVG icon override.
            let refined_json = r##"{
                "schemaVersion": "vibex-theme-file.v1",
                "themes": [
                    {
                        "id": "aurora-light",
                        "name": "Aurora Light",
                        "mode": "light",
                        "semanticColors": { "background": "#f4fbf8", "foreground": "#0d261f", "primary": "#0f766e" }
                    },
                    {
                        "id": "aurora-dark",
                        "name": "Aurora Dark",
                        "mode": "dark",
                        "semanticColors": { "background": "#081519", "foreground": "#e6f9f4", "primary": "#2dd4bf" }
                    }
                ]
            }"##;
            std::fs::write(plugin_dir.join("themes/my-custom-theme.json"), refined_json).unwrap();
            std::fs::write(plugin_dir.join("assets/wp-dark.png"), b"\x89PNG\r\n\x1a\nwp").unwrap();
            let svg_v1 = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><circle cx="8" cy="8" r="4"/></svg>"#;
            std::fs::write(plugin_dir.join("assets/send.svg"), svg_v1).unwrap();
            let manifest_v2: vibex_core::PluginManifest = serde_json::from_value(serde_json::json!({
                "schemaVersion": "vibex-plugin.v1",
                "id": "local.my-custom-theme",
                "slug": "my-custom-theme",
                "name": "Aurora",
                "version": "0.1.0",
                "minVibexVersion": "0.2.0",
                "publisher": "local",
                "license": "MIT",
                "description": "refined",
                "category": "theme",
                "contributes": {
                    "themes": [{
                        "path": "themes/my-custom-theme.json",
                        "wallpaper": { "dark": "assets/wp-dark.png", "dimPercent": 40 },
                        "iconOverrides": { "composer_send": "assets/send.svg" }
                    }]
                },
                "capabilities": { "theme": ["provide"] }
            }))
            .unwrap();
            let (light2, dark2) = preview_live_plugin_theme_from_dir(
                &home,
                &plugin_id,
                "my-custom-theme",
                &plugin_dir,
                &manifest_v2,
                None,
                cx,
            )
            .expect("refined preview");
            assert_eq!(light2.as_deref(), Some("my-custom-theme--aurora-light"));
            assert_eq!(dark2.as_deref(), Some("my-custom-theme--aurora-dark"));
            assert_eq!(active_theme(GpuiThemeMode::Dark).id.as_ref(), "my-custom-theme--aurora-dark");
            assert!(crate::plugin_theme_visuals::active_wallpaper(true).is_some());
            let icon_key_v1 = crate::plugin_theme_visuals::themed_icon_path("composer_send", true)
                .expect("icon v1");

            // Step 2b: In-place SVG edit generates a fresh content-hashed asset key.
            let svg_v2 = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><circle cx="8" cy="8" r="6"/></svg>"#;
            std::fs::write(plugin_dir.join("assets/send.svg"), svg_v2).unwrap();
            preview_live_plugin_theme_from_dir(
                &home,
                &plugin_id,
                "my-custom-theme",
                &plugin_dir,
                &manifest_v2,
                None,
                cx,
            )
            .expect("svg edit preview");
            let icon_key_v2 = crate::plugin_theme_visuals::themed_icon_path("composer_send", true)
                .expect("icon v2");
            assert_ne!(icon_key_v1, icon_key_v2);

            // Step 3: Temporarily invalid JSON during an AI edit must NOT clobber the active skin.
            std::fs::write(plugin_dir.join("themes/my-custom-theme.json"), "{ broken").unwrap();
            assert!(
                preview_live_plugin_theme_from_dir(
                    &home,
                    &plugin_id,
                    "my-custom-theme",
                    &plugin_dir,
                    &manifest_v2,
                    None,
                    cx,
                )
                .is_err()
            );
            assert_eq!(active_theme(GpuiThemeMode::Dark).id.as_ref(), "my-custom-theme--aurora-dark");
            assert!(crate::plugin_theme_visuals::active_wallpaper(true).is_some());

            revert_live_plugin_theme_preview(&home, None, cx);
        });
    }

    #[test]
    fn install_user_theme_files_skips_database_access() {
        let _guard = slot_guard();
        let _slots = SlotRestore::capture();
        let base = std::env::var_os("HOME")
            .map(|h| std::path::PathBuf::from(h).join("tmp"))
            .filter(|p| p.is_dir() || std::fs::create_dir_all(p).is_ok())
            .unwrap_or_else(std::env::temp_dir);
        let root = tempfile::Builder::new()
            .prefix("vibex-user-theme-files-")
            .tempdir_in(base)
            .unwrap();
        let home = root.path();
        std::fs::create_dir_all(home.join("themes")).unwrap();
        std::fs::write(
            home.join("themes/local-startup-test.json"),
            r##"{
                "schemaVersion": "vibex-theme-file.v1",
                "themes": [
                    {
                        "id": "local-startup-file-theme",
                        "name": "Local Startup File Theme",
                        "mode": "dark",
                        "semanticColors": {
                            "background": "#10141c",
                            "foreground": "#f3f6fc",
                            "primary": "#60a5fa"
                        }
                    }
                ]
            }"##,
        )
        .unwrap();
        // Place invalid bytes at `vibex.db`: `install_user_theme_files` must
        // never attempt to open SQLite on the startup UI thread.
        std::fs::write(home.join("vibex.db"), b"not-a-sqlite-database").unwrap();

        install_user_theme_files(home);
        assert!(
            vibex_ui::themes_for(GpuiThemeMode::Dark)
                .any(|def| def.id.as_ref() == "local-startup-file-theme"),
            "file-based user themes should load on frame 1 without opening vibex.db"
        );
        let _ = vibex_ui::reload_dynamic_themes(Vec::new(), Vec::new());
    }
}
