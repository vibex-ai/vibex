//! Unified Native Shell (`nsh`) host adapter for GPUI desktop surfaces.
//!
//! Centralizes the shared lifecycle and environment projection previously
//! duplicated across desktop NSH hosts (`settings_nsh_host`, `topbar_nsh`,
//! `usage`, `forge_hub`, `bot_nsh_host`, and the upcoming `management` Config
//! Center):
//!
//! - GPUI `Hsla` → `ThemeRgba` / CSS hex conversion
//! - 10-language `NshLocale` and `nsh_core::platform::Locale` projection
//! - `NshUiAppearance` extraction (`interface_font_size_px`, `code_font_size_px`,
//!   `window_scale_percent`, font families, `reduced_motion`)
//! - Full `NshThemePalette` + `cssVars.theme` JSON override construction
//! - Linux `TextSystem` font-table reload detection (`needs_font_table_reset`)
//! - Dirty-gated [`NshHostEnv::sync`], [`mount_nsh_view`], and generic
//!   [`NshSurfaceHost<S, C>`].

use std::sync::{Arc, Mutex};

use gpui::{AppContext as _, Context, Entity, Hsla, SharedString, Task, Window};
use gpui_component::ActiveTheme as _;
use vibex_nsh_ui::{NshBridge, NshLocale, NshThemePalette, NshUiAppearance, ThemeRgba};

use crate::locale;

#[derive(Debug, Clone, PartialEq, Eq)]
struct FontProbeState {
    last_font_table_generation: u64,
    last_theme_font_family: SharedString,
    last_theme_mono_font_family: SharedString,
}

/// Thread-safe (`Send + Sync`) guard that avoids calling
/// `cx.text_system().all_font_names()` on steady-state render frames.
///
/// Only probes the text system when [`crate::platform::font_table_generation`]
/// advances or the configured theme font families change; when the font count
/// still matches the baseline, updates the cached probe state so subsequent
/// frames remain O(1).
#[derive(Debug)]
struct FontProbeGuard {
    state: Mutex<FontProbeState>,
}

impl FontProbeGuard {
    fn new(
        font_table_generation: u64,
        theme_font_family: SharedString,
        theme_mono_font_family: SharedString,
    ) -> Self {
        Self {
            state: Mutex::new(FontProbeState {
                last_font_table_generation: font_table_generation,
                last_theme_font_family: theme_font_family,
                last_theme_mono_font_family: theme_mono_font_family,
            }),
        }
    }

    fn needs_reset(
        &self,
        baseline_font_count: usize,
        font_table_generation: u64,
        theme_font_family: &SharedString,
        theme_mono_font_family: &SharedString,
        probe_font_count: impl FnOnce() -> usize,
    ) -> bool {
        {
            let state = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if state.last_font_table_generation == font_table_generation
                && state.last_theme_font_family == *theme_font_family
                && state.last_theme_mono_font_family == *theme_mono_font_family
            {
                return false;
            }
        }
        let current_count = probe_font_count();
        if current_count != baseline_font_count {
            return true;
        }
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.last_font_table_generation = font_table_generation;
        state.last_theme_font_family = theme_font_family.clone();
        state.last_theme_mono_font_family = theme_mono_font_family.clone();
        false
    }
}

/// Compact dirty key for NSH `cssVars.theme` JSON override payloads.
///
/// Comparing against [`NshThemeOverridesKey::matches`] lets steady-state render
/// frames skip all CSS hex formatting, `serde_json::Map` allocation, and JSON
/// serialization with zero heap allocations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NshThemeOverridesKey {
    pub is_dark: bool,
    pub borderless: bool,
    pub colors: [ThemeRgba; 20],
    pub font_sans: Option<String>,
    pub font_mono: Option<String>,
}

impl NshThemeOverridesKey {
    pub(crate) fn matches(
        &self,
        is_dark: bool,
        borderless: bool,
        colors: &[ThemeRgba; 20],
        font_sans: Option<&str>,
        font_mono: Option<&str>,
    ) -> bool {
        self.is_dark == is_dark
            && self.borderless == borderless
            && self.colors == *colors
            && self.font_sans.as_deref() == font_sans
            && self.font_mono.as_deref() == font_mono
    }

    pub(crate) fn from_parts(
        is_dark: bool,
        borderless: bool,
        colors: [ThemeRgba; 20],
        font_sans: Option<&str>,
        font_mono: Option<&str>,
    ) -> Self {
        Self {
            is_dark,
            borderless,
            colors,
            font_sans: font_sans.map(ToOwned::to_owned),
            font_mono: font_mono.map(ToOwned::to_owned),
        }
    }
}

/// Dirty-gates `cssVars.theme` override JSON construction behind
/// [`NshThemeOverridesKey`].
///
/// Returns `Some(&str)` with the newly serialized JSON only when the payload
/// changed and should be pushed to the embedded `AppView`; returns `None` on
/// steady-state frames without calling `build_json`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn sync_cached_theme_overrides<'a>(
    last_key: &mut Option<NshThemeOverridesKey>,
    last_json: &'a mut Option<String>,
    is_dark: bool,
    borderless: bool,
    colors: [ThemeRgba; 20],
    font_sans: Option<&str>,
    font_mono: Option<&str>,
    build_json: impl FnOnce() -> String,
) -> Option<&'a str> {
    if last_json.is_some()
        && last_key
            .as_ref()
            .is_some_and(|key| key.matches(is_dark, borderless, &colors, font_sans, font_mono))
    {
        return None;
    }
    let next_json = build_json();
    *last_key = Some(NshThemeOverridesKey::from_parts(
        is_dark, borderless, colors, font_sans, font_mono,
    ));
    if last_json.as_deref() != Some(next_json.as_str()) {
        *last_json = Some(next_json);
        last_json.as_deref()
    } else {
        None
    }
}

/// Tracked host environment state used to dirty-gate `AppView` updates and
/// trigger NSH snapshot refreshes only when theme, font, scale, or locale
/// actually changes.
pub struct NshHostEnv {
    pub last_dark: bool,
    pub last_theme_overrides: Option<String>,
    last_theme_overrides_key: Option<NshThemeOverridesKey>,
    pub last_ui_scale: f32,
    pub last_font_scale: f32,
    pub last_nsh_locale: Option<nsh_core::platform::Locale>,
    pub last_locale: NshLocale,
    pub last_appearance: NshUiAppearance,
    pub text_system_font_count: usize,
    font_probe: FontProbeGuard,
    pub window_id: Option<gpui::WindowId>,
    pub revision: u64,
    pub borderless: bool,
}

impl NshHostEnv {
    /// Captures the initial theme, typography, zoom, locale, and font-table
    /// state for a freshly mounted embedded `AppView`.
    pub fn capture<T>(reduced_motion: bool, borderless: bool, cx: &Context<T>) -> Self {
        let font_table_generation = crate::platform::font_table_generation();
        let theme = cx.theme();
        let theme_font_family = theme.font_family.clone();
        let theme_mono_font_family = theme.mono_font_family.clone();
        let text_system_font_count = cx.text_system().all_font_names().len();
        let is_dark = theme.is_dark();
        let active_locale = current_nsh_locale();
        let appearance = current_nsh_appearance(reduced_motion, cx);
        let ui_scale = appearance.ui_scale();
        let font_scale = appearance.font_scale();
        let nsh_locale = active_locale.to_nsh_locale();
        let override_colors = resolve_nsh_theme_override_colors(borderless, cx);
        let (font_sans, font_mono) = resolve_nsh_override_fonts(&appearance, &theme_font_family);
        let theme_overrides_json = build_nsh_theme_overrides_json_from_parts(
            borderless,
            &override_colors,
            font_sans,
            font_mono,
        );
        let last_theme_overrides_key = NshThemeOverridesKey::from_parts(
            is_dark,
            borderless,
            override_colors,
            font_sans,
            font_mono,
        );

        Self {
            last_dark: is_dark,
            last_theme_overrides: Some(theme_overrides_json),
            last_theme_overrides_key: Some(last_theme_overrides_key),
            last_ui_scale: ui_scale,
            last_font_scale: font_scale,
            last_nsh_locale: nsh_locale,
            last_locale: active_locale,
            last_appearance: appearance,
            text_system_font_count,
            font_probe: FontProbeGuard::new(
                font_table_generation,
                theme_font_family,
                theme_mono_font_family,
            ),
            window_id: None,
            revision: 1,
            borderless,
        }
    }

    /// Returns `true` if the embedded NSH host was mounted on a different GPUI
    /// window (for example after closing the main window to the system tray and
    /// restoring a new window) and should be recreated so window-bound command
    /// dispatchers and `AppView` window observers rebind to `window`.
    pub fn needs_window_reset(&self, window: &Window) -> bool {
        self.window_id
            .is_some_and(|mounted| mounted != window.window_handle().window_id())
    }

    /// Returns `true` if either the host window changed or GPUI's `TextSystem`
    /// loaded new fonts and the embedded NSH host should be recreated.
    pub fn needs_host_reset<T>(&self, window: &Window, cx: &Context<T>) -> bool {
        self.needs_window_reset(window) || self.needs_font_table_reset(cx)
    }

    /// Returns `true` if GPUI's `TextSystem` loaded new fonts (e.g. Linux system
    /// font switch) and the embedded NSH host should be recreated to refresh its
    /// font table.
    ///
    /// Guards the `all_font_names()` allocation behind the monotonic font table
    /// generation and active theme font family names so steady-state render
    /// frames return `false` in O(1) without querying the OS font list.
    pub fn needs_font_table_reset<T>(&self, cx: &Context<T>) -> bool {
        let font_table_generation = crate::platform::font_table_generation();
        let theme = cx.theme();
        self.font_probe.needs_reset(
            self.text_system_font_count,
            font_table_generation,
            &theme.font_family,
            &theme.mono_font_family,
            || cx.text_system().all_font_names().len(),
        )
    }

    /// Synchronize dark/light appearance, theme CSS overrides, interface zoom,
    /// font scale, and locale onto an existing `nsh_platform_gpui::AppView`.
    ///
    /// Returns `true` if any environment property changed and callers should
    /// push a fresh snapshot to their bridge.
    pub fn sync<T>(
        &mut self,
        nsh_view: &Entity<nsh_platform_gpui::AppView>,
        reduced_motion: bool,
        cx: &mut Context<T>,
    ) -> bool {
        let is_dark = cx.theme().is_dark();
        let theme_font_family = cx.theme().font_family.clone();
        let active_locale = current_nsh_locale();
        let appearance = current_nsh_appearance(reduced_motion, cx);
        let ui_scale = appearance.ui_scale();
        let font_scale = appearance.font_scale();
        let nsh_locale = active_locale.to_nsh_locale();
        let override_colors = resolve_nsh_theme_override_colors(self.borderless, cx);
        let (font_sans, font_mono) = resolve_nsh_override_fonts(&appearance, &theme_font_family);
        let borderless = self.borderless;

        let mut changed = false;

        if self.last_dark != is_dark {
            self.last_dark = is_dark;
            changed = true;
            let nsh_appearance = if is_dark {
                nsh_platform_gpui::Appearance::Dark
            } else {
                nsh_platform_gpui::Appearance::Light
            };
            nsh_view.update(cx, |v, cx| {
                v.set_appearance(nsh_appearance, cx);
            });
        }

        if let Some(theme_overrides_json) = sync_cached_theme_overrides(
            &mut self.last_theme_overrides_key,
            &mut self.last_theme_overrides,
            is_dark,
            borderless,
            override_colors,
            font_sans,
            font_mono,
            || {
                build_nsh_theme_overrides_json_from_parts(
                    borderless,
                    &override_colors,
                    font_sans,
                    font_mono,
                )
            },
        ) {
            changed = true;
            nsh_view.update(cx, |v, cx| {
                let _ = v.set_theme_overrides(Some(theme_overrides_json), cx);
            });
        }

        if (self.last_ui_scale - ui_scale).abs() > 1e-4 {
            self.last_ui_scale = ui_scale;
            changed = true;
            nsh_view.update(cx, |v, cx| {
                v.set_ui_scale(ui_scale, cx);
            });
        }

        if (self.last_font_scale - font_scale).abs() > 1e-4 {
            self.last_font_scale = font_scale;
            changed = true;
            nsh_view.update(cx, |v, cx| {
                v.set_font_scale(Some(font_scale), cx);
            });
        }

        if self.last_nsh_locale != nsh_locale {
            self.last_nsh_locale = nsh_locale;
            changed = true;
            nsh_view.update(cx, |v, cx| {
                v.set_locale(nsh_locale, cx);
            });
        }

        if self.last_locale != active_locale {
            self.last_locale = active_locale;
            changed = true;
        }

        if self.last_appearance != appearance {
            self.last_appearance = appearance;
            changed = true;
        }

        changed
    }

    pub fn next_revision(&mut self) -> u64 {
        self.revision = self.revision.saturating_add(1);
        self.revision
    }
}

/// Generic mounted desktop NSH surface host bundling the `AppView`, typed
/// [`NshBridge`], tracked [`NshHostEnv`], last pushed snapshot, and command
/// dispatch task.
pub struct NshSurfaceHost<S, C> {
    pub view: Entity<nsh_platform_gpui::AppView>,
    pub bridge: Arc<NshBridge<S, C>>,
    pub env: NshHostEnv,
    pub last_snapshot: S,
    pub _command_task: Task<()>,
}

impl<S, C> NshSurfaceHost<S, C>
where
    S: Clone + PartialEq + Send + 'static,
    C: Send + 'static,
{
    pub fn sync_env<T>(&mut self, reduced_motion: bool, cx: &mut Context<T>) -> bool {
        self.bridge.set_reduced_motion(reduced_motion);
        self.env.sync(&self.view, reduced_motion, cx)
    }

    pub fn push_if_changed(&mut self, next_snapshot: S, force: bool) -> bool {
        if force || next_snapshot != self.last_snapshot {
            self.bridge.push_snapshot(next_snapshot.clone());
            self.last_snapshot = next_snapshot;
            true
        } else {
            false
        }
    }

    pub fn stop<T>(&self, cx: &Context<T>) {
        self.view.read(cx).stop();
    }
}

/// Mount an inline NSH root component inside a GPUI `AppView` with full theme,
/// typography, interface zoom, and 10-language locale wiring.
pub fn mount_nsh_view<C, B, T>(
    app_id: &'static str,
    bridge: Arc<B>,
    reduced_motion: bool,
    borderless: bool,
    window: &mut Window,
    cx: &mut Context<T>,
) -> (Entity<nsh_platform_gpui::AppView>, NshHostEnv)
where
    C: nsh_core::prelude::Component<Props = ()> + 'static,
    B: Send + Sync + 'static,
{
    mount_nsh_view_with_components::<C, B, T>(
        app_id,
        bridge,
        reduced_motion,
        borderless,
        |_| {},
        window,
        cx,
    )
}

/// Mount an inline NSH root component and register embedder `NativeComponent`
/// factories on the `AppView` before the root NSH tree loads.
pub fn mount_nsh_view_with_components<C, B, T>(
    app_id: &'static str,
    bridge: Arc<B>,
    reduced_motion: bool,
    borderless: bool,
    register_components: impl FnOnce(&nsh_platform_gpui::AppView),
    window: &mut Window,
    cx: &mut Context<T>,
) -> (Entity<nsh_platform_gpui::AppView>, NshHostEnv)
where
    C: nsh_core::prelude::Component<Props = ()> + 'static,
    B: Send + Sync + 'static,
{
    let mut env = NshHostEnv::capture(reduced_motion, borderless, cx);
    env.window_id = Some(window.window_handle().window_id());
    let nsh_appearance = if env.last_dark {
        nsh_platform_gpui::Appearance::Dark
    } else {
        nsh_platform_gpui::Appearance::Light
    };

    let options = nsh_platform_gpui::AppOptions {
        inline_root: true,
        transparent: true,
        app_id: app_id.to_owned(),
        appearance: nsh_platform_gpui::Appearance::System,
        context: nsh_core::element::EngineContext::default().with(bridge),
        ..Default::default()
    };

    let overrides_init = env.last_theme_overrides.clone().unwrap_or_default();
    let ui_scale = env.last_ui_scale;
    let font_scale = env.last_font_scale;
    let nsh_locale = env.last_nsh_locale;
    let mut register = Some(register_components);
    let nsh_view = cx.new(|cx| {
        let view = nsh_platform_gpui::AppView::new(options, window, cx);
        if let Some(register_fn) = register.take() {
            register_fn(&view);
        }
        view.on_app_error(move |err| {
            tracing::error!(
                app_id,
                kind = ?err.kind,
                fatal = err.is_fatal(),
                message = %err.message,
                stack = ?err.stack,
                "embedded NSH surface reported runtime error"
            );
        });
        view.set_appearance(nsh_appearance, cx);
        let _ = view.set_theme_overrides(Some(&overrides_init), cx);
        view.set_ui_scale(ui_scale, cx);
        view.set_font_scale(Some(font_scale), cx);
        view.set_locale(nsh_locale, cx);
        let mut root = nsh_platform_gpui::Root::of::<C>().app_id(app_id);
        if let Ok(tokens) = nsh_base::tokens_of(None) {
            root = root.tokens(tokens);
        }
        view.load(nsh_platform_gpui::App::Rust(root));
        view
    });

    (nsh_view, env)
}

/// Active desktop locale projected into [`NshLocale`].
pub fn current_nsh_locale() -> NshLocale {
    NshLocale::from_shared(locale::shared_locale())
}

/// Active desktop typography, zoom, and motion appearance projected into
/// [`NshUiAppearance`].
pub fn current_nsh_appearance<T>(reduced_motion: bool, cx: &Context<T>) -> NshUiAppearance {
    let t = cx.theme();
    let fallback_iface = f32::from(t.font_size).round().clamp(11.0, 22.0) as u16;
    let fallback_mono = f32::from(t.mono_font_size).round().clamp(10.0, 22.0) as u16;
    let iface_px = crate::theme::active_interface_font_size_px(fallback_iface);
    let mono_px = crate::theme::active_code_font_size_px(fallback_mono);
    let window_scale_percent = crate::theme::active_window_scale_percent();
    let ui_font_family = {
        let trimmed = t.font_family.as_ref().trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case(".SystemUIFont") {
            None
        } else {
            Some(trimmed.to_string())
        }
    };
    let code_font_family = {
        let trimmed = t.mono_font_family.as_ref().trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case(".SystemUIFont") {
            None
        } else {
            Some(trimmed.to_string())
        }
    };
    NshUiAppearance {
        interface_font_size_px: iface_px,
        code_font_size_px: mono_px,
        window_scale_percent,
        ui_font_family,
        code_font_family,
        reduced_motion,
    }
}

/// Lifted floating popover surface that stays visibly distinct from the sidebar
/// in dark themes while remaining pure popover surface in light themes.
///
/// Preserves `t.popover.a` so fixed frosted-glass popover translucency is never
/// altered by the dark-mode lift mix.
pub fn elevated_popover_surface<T>(cx: &Context<T>) -> Hsla {
    let t = cx.theme();
    if t.is_dark() {
        crate::motion::mix(t.popover.alpha(1.0), t.foreground, 0.045).alpha(t.popover.a)
    } else {
        t.popover
    }
}

/// Project the active GPUI `cx.theme()` into a full [`NshThemePalette`].
pub fn build_nsh_theme_palette<T>(cx: &Context<T>) -> NshThemePalette {
    let t = cx.theme();
    let is_dark = t.is_dark();
    let composer_surface = crate::theme::semantic_color("composer-surface", is_dark);
    let input_bg = if is_dark {
        crate::motion::mix(
            composer_surface,
            crate::theme::semantic_color("foreground", is_dark),
            0.055,
        )
    } else {
        composer_surface
    };

    NshThemePalette {
        dark: is_dark,
        canvas_bg: hsla_to_theme_rgba(t.background),
        sidebar_bg: hsla_to_theme_rgba(t.sidebar),
        surface_card: hsla_to_theme_rgba(crate::theme::module_surface(is_dark)),
        surface_tile: hsla_to_theme_rgba(crate::theme::module_tile_surface(is_dark)),
        surface_elevated: hsla_to_theme_rgba(t.popover),
        surface_subtle: hsla_to_theme_rgba(t.foreground.opacity(if is_dark {
            0.06
        } else {
            0.055
        })),
        surface_hover: hsla_to_theme_rgba(crate::theme::hover_wash(is_dark)),
        surface_active: hsla_to_theme_rgba(crate::theme::active_wash(is_dark)),
        pill_track: hsla_to_theme_rgba(crate::theme::tab_strip_plate(t)),
        input_bg: hsla_to_theme_rgba(input_bg),
        fg: hsla_to_theme_rgba(t.foreground),
        fg_secondary: hsla_to_theme_rgba(t.secondary_foreground),
        fg_muted: hsla_to_theme_rgba(t.muted_foreground),
        primary: hsla_to_theme_rgba(t.primary),
        primary_fg: hsla_to_theme_rgba(t.primary_foreground),
        info: hsla_to_theme_rgba(t.info),
        success: hsla_to_theme_rgba(t.success),
        warning: hsla_to_theme_rgba(t.warning),
        danger: hsla_to_theme_rgba(t.danger),
        chart_1: hsla_to_theme_rgba(crate::theme::semantic_color("chart-1", is_dark)),
        chart_2: hsla_to_theme_rgba(crate::theme::semantic_color("chart-2", is_dark)),
        chart_3: hsla_to_theme_rgba(crate::theme::semantic_color("chart-3", is_dark)),
        chart_4: hsla_to_theme_rgba(crate::theme::semantic_color("chart-4", is_dark)),
        chart_5: hsla_to_theme_rgba(crate::theme::semantic_color("chart-5", is_dark)),
        chart_6: hsla_to_theme_rgba(crate::theme::semantic_color("chart-category-6", is_dark)),
    }
}

/// Convert a GPUI `Hsla` color into packed `0xRRGGBBAA` [`ThemeRgba`].
pub fn hsla_to_theme_rgba(color: Hsla) -> ThemeRgba {
    let rgba: gpui::Rgba = color.into();
    let r = (rgba.r.clamp(0.0, 1.0) * 255.0).round() as u32;
    let g = (rgba.g.clamp(0.0, 1.0) * 255.0).round() as u32;
    let b = (rgba.b.clamp(0.0, 1.0) * 255.0).round() as u32;
    let a = (rgba.a.clamp(0.0, 1.0) * 255.0).round() as u32;
    ThemeRgba((r << 24) | (g << 16) | (b << 8) | a)
}

/// Convert a packed `0xRRGGBBAA` [`ThemeRgba`] into `#rrggbb` (or `#rrggbbaa`
/// when translucent).
pub(crate) fn theme_rgba_to_css_hex(color: ThemeRgba) -> String {
    let [r, g, b, a] = color.0.to_be_bytes();
    if a >= 254 {
        format!("#{r:02x}{g:02x}{b:02x}")
    } else {
        format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
    }
}

/// Convert a GPUI `Hsla` color into `#rrggbb` (or `#rrggbbaa` when translucent).
pub fn hsla_to_css_hex(color: Hsla) -> String {
    theme_rgba_to_css_hex(hsla_to_theme_rgba(color))
}

fn resolve_nsh_theme_override_colors<T>(borderless: bool, cx: &Context<T>) -> [ThemeRgba; 20] {
    let t = cx.theme();
    let is_dark = t.is_dark();
    [
        hsla_to_theme_rgba(t.background),
        hsla_to_theme_rgba(t.foreground),
        hsla_to_theme_rgba(crate::theme::module_surface(is_dark)),
        hsla_to_theme_rgba(t.popover),
        hsla_to_theme_rgba(t.popover_foreground),
        hsla_to_theme_rgba(t.primary),
        hsla_to_theme_rgba(t.primary_foreground),
        hsla_to_theme_rgba(t.secondary),
        hsla_to_theme_rgba(t.secondary_foreground),
        hsla_to_theme_rgba(t.muted),
        hsla_to_theme_rgba(t.muted_foreground),
        hsla_to_theme_rgba(t.accent),
        hsla_to_theme_rgba(t.accent_foreground),
        hsla_to_theme_rgba(t.danger),
        hsla_to_theme_rgba(t.danger_foreground),
        if borderless {
            ThemeRgba(0)
        } else {
            hsla_to_theme_rgba(t.border)
        },
        hsla_to_theme_rgba(if borderless {
            crate::theme::semantic_color("composer-surface", is_dark)
        } else {
            t.input
        }),
        hsla_to_theme_rgba(t.ring),
        hsla_to_theme_rgba(t.sidebar),
        hsla_to_theme_rgba(t.sidebar_foreground),
    ]
}

fn resolve_nsh_override_fonts<'a>(
    appearance: &'a NshUiAppearance,
    theme_font_family: &'a SharedString,
) -> (Option<&'a str>, Option<&'a str>) {
    let font_sans = appearance
        .ui_font_family
        .as_deref()
        .map(str::trim)
        .filter(|sans| !sans.is_empty())
        .or_else(|| {
            let sans = theme_font_family.as_ref().trim();
            (!sans.is_empty() && !sans.eq_ignore_ascii_case(".SystemUIFont")).then_some(sans)
        });
    let font_mono = appearance
        .code_font_family
        .as_deref()
        .map(str::trim)
        .filter(|mono| !mono.is_empty());
    (font_sans, font_mono)
}

fn build_nsh_theme_overrides_json_from_parts(
    borderless: bool,
    colors: &[ThemeRgba; 20],
    font_sans: Option<&str>,
    font_mono: Option<&str>,
) -> String {
    let mut theme = serde_json::Map::new();
    theme.insert(
        "background".to_string(),
        serde_json::Value::String(theme_rgba_to_css_hex(colors[0])),
    );
    theme.insert(
        "foreground".to_string(),
        serde_json::Value::String(theme_rgba_to_css_hex(colors[1])),
    );
    theme.insert(
        "card".to_string(),
        serde_json::Value::String(theme_rgba_to_css_hex(colors[2])),
    );
    theme.insert(
        "card-foreground".to_string(),
        serde_json::Value::String(theme_rgba_to_css_hex(colors[1])),
    );
    theme.insert(
        "popover".to_string(),
        serde_json::Value::String(theme_rgba_to_css_hex(colors[3])),
    );
    theme.insert(
        "popover-foreground".to_string(),
        serde_json::Value::String(theme_rgba_to_css_hex(colors[4])),
    );
    theme.insert(
        "primary".to_string(),
        serde_json::Value::String(theme_rgba_to_css_hex(colors[5])),
    );
    theme.insert(
        "primary-foreground".to_string(),
        serde_json::Value::String(theme_rgba_to_css_hex(colors[6])),
    );
    theme.insert(
        "secondary".to_string(),
        serde_json::Value::String(theme_rgba_to_css_hex(colors[7])),
    );
    theme.insert(
        "secondary-foreground".to_string(),
        serde_json::Value::String(theme_rgba_to_css_hex(colors[8])),
    );
    theme.insert(
        "muted".to_string(),
        serde_json::Value::String(theme_rgba_to_css_hex(colors[9])),
    );
    theme.insert(
        "muted-foreground".to_string(),
        serde_json::Value::String(theme_rgba_to_css_hex(colors[10])),
    );
    theme.insert(
        "accent".to_string(),
        serde_json::Value::String(theme_rgba_to_css_hex(colors[11])),
    );
    theme.insert(
        "accent-foreground".to_string(),
        serde_json::Value::String(theme_rgba_to_css_hex(colors[12])),
    );
    theme.insert(
        "destructive".to_string(),
        serde_json::Value::String(theme_rgba_to_css_hex(colors[13])),
    );
    theme.insert(
        "destructive-foreground".to_string(),
        serde_json::Value::String(theme_rgba_to_css_hex(colors[14])),
    );
    theme.insert(
        "border".to_string(),
        serde_json::Value::String(if borderless {
            "transparent".to_string()
        } else {
            theme_rgba_to_css_hex(colors[15])
        }),
    );
    theme.insert(
        "input".to_string(),
        serde_json::Value::String(theme_rgba_to_css_hex(colors[16])),
    );
    theme.insert(
        "ring".to_string(),
        serde_json::Value::String(theme_rgba_to_css_hex(colors[17])),
    );
    theme.insert(
        "sidebar".to_string(),
        serde_json::Value::String(theme_rgba_to_css_hex(colors[18])),
    );
    theme.insert(
        "sidebar-foreground".to_string(),
        serde_json::Value::String(theme_rgba_to_css_hex(colors[19])),
    );

    if let Some(sans) = font_sans {
        theme.insert(
            "font-sans".to_string(),
            serde_json::Value::String(sans.to_string()),
        );
    }

    if let Some(mono) = font_mono {
        theme.insert(
            "font-mono".to_string(),
            serde_json::Value::String(mono.to_string()),
        );
    }

    serde_json::json!({
        "cssVars": {
            "theme": theme,
        }
    })
    .to_string()
}

/// Build the `cssVars.theme` JSON override payload for `nsh_platform_gpui::AppView`.
///
/// When `borderless` is `true`, `"border"` is overridden to `"transparent"` so
/// built-in `nsh-base` primitives stay visually borderless across every theme.
pub fn build_nsh_theme_overrides_json<T>(
    appearance: &NshUiAppearance,
    borderless: bool,
    cx: &Context<T>,
) -> String {
    let theme_font_family = cx.theme().font_family.clone();
    let colors = resolve_nsh_theme_override_colors(borderless, cx);
    let (font_sans, font_mono) = resolve_nsh_override_fonts(appearance, &theme_font_family);
    build_nsh_theme_overrides_json_from_parts(borderless, &colors, font_sans, font_mono)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hsla_conversion_handles_opaque_and_translucent_colors() {
        let opaque: Hsla = gpui::rgb(0x2563EB).into();
        assert_eq!(hsla_to_css_hex(opaque), "#2563eb");
        assert_eq!(hsla_to_theme_rgba(opaque), ThemeRgba(0x2563_EBFF));

        let half = opaque.opacity(0.5);
        assert_eq!(hsla_to_css_hex(half), "#2563eb80");
        assert_eq!(hsla_to_theme_rgba(half), ThemeRgba(0x2563_EB80));
    }

    #[test]
    fn current_locale_maps_cleanly_to_nsh_locale() {
        let loc = current_nsh_locale();
        assert!(!loc.bcp47().is_empty());
        assert!(loc.to_nsh_locale().is_some());
    }

    #[test]
    fn nsh_host_env_remains_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<NshHostEnv>();
    }

    #[test]
    fn font_probe_guard_skips_probe_on_steady_state_and_detects_count_change() {
        let sans = SharedString::from("Inter");
        let mono = SharedString::from("JetBrains Mono");
        let guard = FontProbeGuard::new(1, sans.clone(), mono.clone());

        let mut probes = 0usize;
        // Steady-state frames never probe the text system font table.
        for _ in 0..8 {
            assert!(!guard.needs_reset(120, 1, &sans, &mono, || {
                probes += 1;
                120
            }));
        }
        assert_eq!(probes, 0);

        // Generation bump with unchanged font count probes once and updates cache.
        assert!(!guard.needs_reset(120, 2, &sans, &mono, || {
            probes += 1;
            120
        }));
        assert_eq!(probes, 1);
        assert!(!guard.needs_reset(120, 2, &sans, &mono, || {
            probes += 1;
            120
        }));
        assert_eq!(probes, 1);

        // Theme font family change with unchanged count probes once and updates cache.
        let next_sans = SharedString::from("IBM Plex Sans");
        assert!(!guard.needs_reset(120, 2, &next_sans, &mono, || {
            probes += 1;
            120
        }));
        assert_eq!(probes, 2);
        assert!(!guard.needs_reset(120, 2, &next_sans, &mono, || {
            probes += 1;
            120
        }));
        assert_eq!(probes, 2);

        // Generation bump with a newly registered font triggers a host reset.
        assert!(guard.needs_reset(120, 3, &next_sans, &mono, || {
            probes += 1;
            121
        }));
        assert_eq!(probes, 3);
    }

    #[test]
    fn cached_theme_overrides_skips_serialization_until_key_changes() {
        let mut colors = [ThemeRgba(0x1122_33FF); 20];
        let mut last_key = None;
        let mut last_json = None;
        let mut builds = 0usize;

        let first = sync_cached_theme_overrides(
            &mut last_key,
            &mut last_json,
            true,
            false,
            colors,
            Some("Inter"),
            Some("JetBrains Mono"),
            || {
                builds += 1;
                build_nsh_theme_overrides_json_from_parts(
                    false,
                    &colors,
                    Some("Inter"),
                    Some("JetBrains Mono"),
                )
            },
        );
        assert!(first.is_some());
        assert_eq!(builds, 1);

        // Steady-state frames with identical key perform zero builds.
        for _ in 0..8 {
            let hit = sync_cached_theme_overrides(
                &mut last_key,
                &mut last_json,
                true,
                false,
                colors,
                Some("Inter"),
                Some("JetBrains Mono"),
                || {
                    builds += 1;
                    unreachable!("cache hit must not serialize theme overrides JSON");
                },
            );
            assert!(hit.is_none());
        }
        assert_eq!(builds, 1);

        // Mutating any color or font invalidates the key and rebuilds once.
        colors[5] = ThemeRgba(0x2563_EBFF);
        let updated = sync_cached_theme_overrides(
            &mut last_key,
            &mut last_json,
            true,
            false,
            colors,
            Some("Inter"),
            Some("JetBrains Mono"),
            || {
                builds += 1;
                build_nsh_theme_overrides_json_from_parts(
                    false,
                    &colors,
                    Some("Inter"),
                    Some("JetBrains Mono"),
                )
            },
        );
        assert!(updated.is_some_and(|json| json.contains("#2563eb")));
        assert_eq!(builds, 2);

        let font_updated = sync_cached_theme_overrides(
            &mut last_key,
            &mut last_json,
            true,
            false,
            colors,
            Some("IBM Plex Sans"),
            Some("JetBrains Mono"),
            || {
                builds += 1;
                build_nsh_theme_overrides_json_from_parts(
                    false,
                    &colors,
                    Some("IBM Plex Sans"),
                    Some("JetBrains Mono"),
                )
            },
        );
        assert!(font_updated.is_some_and(|json| json.contains("IBM Plex Sans")));
        assert_eq!(builds, 3);
    }

    fn is_ident_char(byte: u8) -> bool {
        byte.is_ascii_alphanumeric() || byte == b'_'
    }

    fn strip_cfg_test_section(source: &str) -> &str {
        for marker in ["\n#[cfg(test)]\n", "\n#[cfg(test)]\r\n"] {
            if let Some(index) = source.find(marker) {
                return &source[..index];
            }
        }
        source
    }

    /// Replaces Rust comments, string literals, and char literals with spaces
    /// while preserving newlines so line numbers and delimiter nesting stay
    /// accurate for static source checks.
    fn strip_comments_and_strings(source: &str) -> String {
        let bytes = source.as_bytes();
        let len = bytes.len();
        let mut out = Vec::with_capacity(len);
        let mut i = 0usize;

        while i < len {
            let b = bytes[i];

            // Line comment `// ...`
            if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
                while i < len && bytes[i] != b'\n' {
                    out.push(b' ');
                    i += 1;
                }
                continue;
            }

            // Block comment `/* ... */` (supports nesting)
            if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
                out.extend_from_slice(b"  ");
                i += 2;
                let mut depth = 1usize;
                while i < len && depth > 0 {
                    if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
                        depth += 1;
                        out.extend_from_slice(b"  ");
                        i += 2;
                    } else if bytes[i] == b'*' && i + 1 < len && bytes[i + 1] == b'/' {
                        depth -= 1;
                        out.extend_from_slice(b"  ");
                        i += 2;
                    } else if bytes[i] == b'\n' {
                        out.push(b'\n');
                        i += 1;
                    } else {
                        out.push(b' ');
                        i += 1;
                    }
                }
                continue;
            }

            // Raw string literal `r"..."`, `r#"..."#`, `br#"..."#`, `cr#"..."#`
            if b == b'r' {
                let prev_is_ident = i > 0 && is_ident_char(bytes[i - 1]);
                let raw_prefix_ok = !prev_is_ident
                    || ((bytes[i - 1] == b'b' || bytes[i - 1] == b'c')
                        && (i < 2 || !is_ident_char(bytes[i - 2])));
                if raw_prefix_ok {
                    let mut j = i + 1;
                    while j < len && bytes[j] == b'#' {
                        j += 1;
                    }
                    if j < len && bytes[j] == b'"' {
                        let hashes = j - (i + 1);
                        let start = i;
                        i = j + 1;
                        out.resize(out.len() + (i - start), b' ');
                        while i < len {
                            if bytes[i] == b'"'
                                && i + hashes < len
                                && bytes[i + 1..=i + hashes].iter().all(|&c| c == b'#')
                            {
                                out.resize(out.len() + 1 + hashes, b' ');
                                i += 1 + hashes;
                                break;
                            }
                            out.push(if bytes[i] == b'\n' { b'\n' } else { b' ' });
                            i += 1;
                        }
                        continue;
                    }
                }
            }

            // Normal string literal `"..."`
            if b == b'"' {
                out.push(b' ');
                i += 1;
                while i < len {
                    let c = bytes[i];
                    if c == b'\\' && i + 1 < len {
                        out.push(b' ');
                        out.push(if bytes[i + 1] == b'\n' { b'\n' } else { b' ' });
                        i += 2;
                    } else if c == b'"' {
                        out.push(b' ');
                        i += 1;
                        break;
                    } else {
                        out.push(if c == b'\n' { b'\n' } else { b' ' });
                        i += 1;
                    }
                }
                continue;
            }

            // Char literal `'a'`, `'\''`, `'\u{...}'` (preserve lifetimes like `'a` / `'static`)
            if b == b'\'' && i + 1 < len {
                if bytes[i + 1] == b'\\' && i + 2 < len {
                    let mut j = i + 3;
                    while j < len && j - i <= 16 && bytes[j] != b'\n' {
                        if bytes[j] == b'\'' {
                            out.resize(out.len() + (j - i + 1), b' ');
                            i = j + 1;
                            break;
                        }
                        j += 1;
                    }
                    if i == j + 1 {
                        continue;
                    }
                } else if i + 2 < len && bytes[i + 1] != b'\n' && bytes[i + 2] == b'\'' {
                    out.extend_from_slice(b"   ");
                    i += 3;
                    continue;
                }
            }

            out.push(b);
            i += 1;
        }

        String::from_utf8(out).expect("stripped ASCII/UTF-8 bytes remain valid UTF-8")
    }

    fn find_matching_paren(bytes: &[u8], open_paren: usize) -> usize {
        let mut depth = 0usize;
        let mut i = open_paren;
        while i < bytes.len() {
            match bytes[i] {
                b'(' => depth += 1,
                b')' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return i + 1;
                    }
                }
                _ => {}
            }
            i += 1;
        }
        bytes.len()
    }

    fn ident_before(bytes: &[u8], end: usize) -> Option<(usize, &str)> {
        let mut e = end;
        while e > 0 && bytes[e - 1].is_ascii_whitespace() {
            e -= 1;
        }
        let mut s = e;
        while s > 0 && is_ident_char(bytes[s - 1]) {
            s -= 1;
        }
        (s < e).then(|| (s, std::str::from_utf8(&bytes[s..e]).unwrap_or("")))
    }

    /// Masks the argument lists of recognized Tokio off-thread dispatch calls
    /// while preserving newlines so awaits executed inside Tokio are excluded.
    fn mask_off_thread_calls(stripped: &str) -> String {
        let bytes = stripped.as_bytes();
        let mut masked = bytes.to_vec();

        let direct_wrappers = [
            "gpui_tokio::Tokio::spawn_result",
            "gpui_tokio::Tokio::spawn",
            "Tokio::spawn_result",
            "Tokio::spawn",
            "tokio::spawn",
            "management_off_thread",
            "run_workflow_read",
            "run_workflow_mutation",
        ];

        for wrapper in direct_wrappers {
            let mut search_from = 0usize;
            while let Some(rel) = stripped[search_from..].find(wrapper) {
                let start = search_from + rel;
                let after = start + wrapper.len();
                let boundary_ok = start == 0 || !is_ident_char(bytes[start - 1]);
                let mut open = after;
                while open < bytes.len() && bytes[open].is_ascii_whitespace() {
                    open += 1;
                }
                if boundary_ok && open < bytes.len() && bytes[open] == b'(' {
                    let close = find_matching_paren(bytes, open);
                    for byte in &mut masked[start..close] {
                        if *byte != b'\n' {
                            *byte = b' ';
                        }
                    }
                    search_from = close;
                } else {
                    search_from = after;
                }
            }
        }

        // Mask `<tokio_handle>.spawn(...)` and `Tokio::handle(...).spawn(...)`,
        // without masking GPUI foreground `cx.spawn(...)`.
        for method in ["spawn_blocking", "spawn"] {
            let mut search_from = 0usize;
            while let Some(rel) = stripped[search_from..].find(method) {
                let start = search_from + rel;
                let after = start + method.len();
                search_from = after;

                let boundary_before = start == 0 || !is_ident_char(bytes[start - 1]);
                let boundary_after = after == bytes.len() || !is_ident_char(bytes[after]);
                if !boundary_before || !boundary_after {
                    continue;
                }

                let mut dot = start;
                while dot > 0 && bytes[dot - 1].is_ascii_whitespace() {
                    dot -= 1;
                }
                if dot == 0 || bytes[dot - 1] != b'.' {
                    continue;
                }
                let before_dot = dot - 1;

                let mut open = after;
                while open < bytes.len() && bytes[open].is_ascii_whitespace() {
                    open += 1;
                }
                if open >= bytes.len() || bytes[open] != b'(' {
                    continue;
                }

                let mut receiver_end = before_dot;
                while receiver_end > 0 && bytes[receiver_end - 1].is_ascii_whitespace() {
                    receiver_end -= 1;
                }

                let is_tokio_receiver = if receiver_end > 0 && bytes[receiver_end - 1] == b')' {
                    // Match `Tokio::handle(...)`
                    let mut depth = 0usize;
                    let mut k = receiver_end;
                    while k > 0 {
                        k -= 1;
                        match bytes[k] {
                            b')' => depth += 1,
                            b'(' => {
                                depth = depth.saturating_sub(1);
                                if depth == 0 {
                                    break;
                                }
                            }
                            _ => {}
                        }
                    }
                    stripped[..k].trim_end().ends_with("Tokio::handle")
                } else if let Some((_, ident)) = ident_before(bytes, receiver_end) {
                    let lower = ident.to_ascii_lowercase();
                    lower.contains("tokio") || lower.contains("handle") || lower == "rt"
                } else {
                    false
                };

                if is_tokio_receiver {
                    let close = find_matching_paren(bytes, open);
                    for byte in &mut masked[start..close] {
                        if *byte != b'\n' {
                            *byte = b' ';
                        }
                    }
                }
            }
        }

        String::from_utf8(masked).expect("masked source remains valid UTF-8")
    }

    fn statement_contains_backend_call(statement: &str) -> bool {
        let bytes = statement.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            if is_ident_char(bytes[i]) {
                let start = i;
                while i < bytes.len() && is_ident_char(bytes[i]) {
                    i += 1;
                }
                let ident = &statement[start..i];
                if ident.to_ascii_lowercase().contains("backend") {
                    let mut j = i;
                    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    if j < bytes.len() && bytes[j] == b'.' {
                        j += 1;
                        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                            j += 1;
                        }
                        let method_start = j;
                        while j < bytes.len() && is_ident_char(bytes[j]) {
                            j += 1;
                        }
                        if j > method_start {
                            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                                j += 1;
                            }
                            if j < bytes.len() && bytes[j] == b'(' {
                                return true;
                            }
                        }
                    }
                }
            } else {
                i += 1;
            }
        }
        false
    }

    /// Scans production code for `backend.<service>(...).await` statements polled
    /// directly inside GPUI foreground `cx.spawn` / `cx.spawn_in` tasks rather
    /// than offloaded onto the Tokio runtime.
    fn nsh_host_backend_awaited_by_foreground_tasks(source: &str) -> Vec<String> {
        let production = strip_cfg_test_section(source);
        let stripped = strip_comments_and_strings(production);
        let masked = mask_off_thread_calls(&stripped);
        let bytes = masked.as_bytes();
        let raw_lines: Vec<&str> = production.lines().collect();

        let mut violations = Vec::new();
        for method in ["spawn_in", "spawn"] {
            let mut search_from = 0usize;
            while let Some(rel) = masked[search_from..].find(method) {
                let start = search_from + rel;
                let after = start + method.len();
                search_from = after;

                let boundary_before = start == 0 || !is_ident_char(bytes[start - 1]);
                let boundary_after = after == bytes.len() || !is_ident_char(bytes[after]);
                if !boundary_before || !boundary_after {
                    continue;
                }

                let mut dot = start;
                while dot > 0 && bytes[dot - 1].is_ascii_whitespace() {
                    dot -= 1;
                }
                if dot == 0 || bytes[dot - 1] != b'.' {
                    continue;
                }
                let Some((_, receiver)) = ident_before(bytes, dot - 1) else {
                    continue;
                };
                if receiver != "cx" {
                    continue;
                }

                let mut open = after;
                while open < bytes.len() && bytes[open].is_ascii_whitespace() {
                    open += 1;
                }
                if open >= bytes.len() || bytes[open] != b'(' {
                    continue;
                }
                let close = find_matching_paren(bytes, open);
                let body = &masked[open..close];
                let body_bytes = body.as_bytes();

                let mut await_from = 0usize;
                while let Some(aw_rel) = body[await_from..].find(".await") {
                    let aw_pos = await_from + aw_rel;
                    let aw_end = aw_pos + ".await".len();
                    await_from = aw_end;

                    if aw_end < body_bytes.len() && is_ident_char(body_bytes[aw_end]) {
                        continue;
                    }

                    let mut stmt_start = aw_pos;
                    let mut paren_depth = 0usize;
                    let mut brace_depth = 0usize;
                    while stmt_start > 0 {
                        let prev = body_bytes[stmt_start - 1];
                        match prev {
                            b')' => paren_depth += 1,
                            b'(' => {
                                if paren_depth > 0 {
                                    paren_depth -= 1;
                                } else {
                                    break;
                                }
                            }
                            b'}' => {
                                if paren_depth > 0
                                    || brace_depth > 0
                                    || body[stmt_start..aw_pos].trim().is_empty()
                                {
                                    brace_depth += 1;
                                } else {
                                    break;
                                }
                            }
                            b'{' => {
                                if brace_depth > 0 {
                                    brace_depth -= 1;
                                } else {
                                    break;
                                }
                            }
                            b';' if paren_depth == 0 && brace_depth == 0 => break,
                            _ => {}
                        }
                        stmt_start -= 1;
                    }
                    let stmt = &body[stmt_start..aw_pos];
                    if statement_contains_backend_call(stmt) {
                        let abs_offset = open + aw_pos;
                        let line_idx = masked[..abs_offset].bytes().filter(|&b| b == b'\n').count();
                        let preview = raw_lines
                            .get(line_idx)
                            .map(|line| line.trim())
                            .unwrap_or_default();
                        violations.push(format!("line {}: {}", line_idx + 1, preview));
                    }
                }
            }
        }

        violations.sort();
        violations.dedup();
        violations
    }

    fn collect_nsh_host_files(src_root: &std::path::Path) -> Vec<(String, String)> {
        fn walk(base: &std::path::Path, dir: &std::path::Path, out: &mut Vec<(String, String)>) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    if path.file_name().and_then(|n| n.to_str()) == Some("tests") {
                        continue;
                    }
                    walk(base, &path, out);
                    continue;
                }
                if path.extension().and_then(|e| e.to_str()) != Some("rs") {
                    continue;
                }
                let Some(rel) = path
                    .strip_prefix(base)
                    .ok()
                    .and_then(|p| p.to_str())
                    .map(|s| s.replace('\\', "/"))
                else {
                    continue;
                };
                if rel == "nsh_host.rs"
                    || rel.ends_with("_tests.rs")
                    || rel.ends_with("_test.rs")
                    || rel.ends_with("/tests.rs")
                    || rel == "tests.rs"
                {
                    continue;
                }
                let Ok(source) = std::fs::read_to_string(&path) else {
                    continue;
                };
                let prod = strip_cfg_test_section(&source);
                let is_nsh_host = rel.contains("nsh")
                    || prod.contains("mount_nsh_view")
                    || prod.contains("NshSurfaceHost")
                    || prod.contains("nsh_platform_gpui::AppView")
                    || prod.contains("NshBridge");
                if is_nsh_host {
                    out.push((rel, source));
                }
            }
        }

        let mut files = Vec::new();
        walk(src_root, src_root, &mut files);
        files.sort_by(|a, b| a.0.cmp(&b.0));
        files
    }

    #[test]
    fn nsh_hosts_never_await_backend_in_foreground_cx_spawn() {
        let src_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let hosts = collect_nsh_host_files(&src_root);
        let discovered: Vec<&str> = hosts.iter().map(|(rel, _)| rel.as_str()).collect();

        for required in [
            "workflow_flowchart.rs",
            "settings_nsh_host.rs",
            "bot_nsh_host.rs",
            "bot_live_pill.rs",
            "forge_hub.rs",
            "usage.rs",
            "topbar_nsh.rs",
            "management/nsh_bridge.rs",
            "onboarding_nsh/wiring.rs",
            "app/foundation_settings.rs",
            "app/whats_new_wiring.rs",
        ] {
            assert!(
                discovered.contains(&required),
                "expected NSH host `{required}` to be covered by foreground cx.spawn guard; discovered: {discovered:#?}"
            );
        }

        for (rel, source) in hosts {
            let violations = nsh_host_backend_awaited_by_foreground_tasks(&source);
            assert!(
                violations.is_empty(),
                "{rel}: offload backend async calls onto Tokio (`gpui_tokio::Tokio::spawn`, \
                 `run_workflow_read`/`run_workflow_mutation`, `management_off_thread`, or a \
                 Tokio handle) instead of awaiting them inside GPUI `cx.spawn`: {violations:#?}"
            );
        }
    }

    #[test]
    fn nsh_host_foreground_guard_catches_direct_backend_await() {
        let bad_spawn = r#"
fn start_run(&mut self, cx: &mut Context<Self>) {
    cx.spawn(async move |this, cx| {
        let result = backend
            .management()
            .start_automation_run(MutationRequest::new(AutomationRunStartRequest {
                graph_id: graph.id.clone(),
                now_ms: Some(1_000),
            }))
            .await;
        let _ = this.update(cx, |_, _| {});
    })
    .detach();
}
"#;
        assert_eq!(
            nsh_host_backend_awaited_by_foreground_tasks(bad_spawn).len(),
            1,
            "direct backend await with struct literal inside cx.spawn must be flagged"
        );

        let bad_spawn_in = r#"
fn archive(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    cx.spawn_in(window, async move |_, _| {
        let _ = archive_backend.management().archive_automation_graph(id).await;
    })
    .detach();
}
"#;
        assert_eq!(
            nsh_host_backend_awaited_by_foreground_tasks(bad_spawn_in).len(),
            1,
            "direct backend await inside cx.spawn_in must be flagged"
        );

        let good_offloaded = r#"
fn ok_cases(&mut self, cx: &mut Context<Self>) {
    // backend.management().start_automation_run(req).await inside comment is ignored
    let runner = gpui_tokio::Tokio::spawn(cx, async move {
        backend.management().start_automation_run(req).await
    });
    let task = run_workflow_mutation(cx, async move {
        backend.management().resume_automation_run(req).await
    });
    cx.spawn(async move |this, cx| {
        let _note = "backend.management().start_automation_run(req).await";
        let _a = runner.await;
        let _b = task.await;
        let _c = event_tokio
            .spawn(async move { backend.bot().get_bot_live_snapshot().await })
            .await;
        let _d = management_off_thread(cx, async move {
            backend.management().model_gateway_snapshot().await
        })
        .await;
        let _ = this.update(cx, |_, _| {});
    })
    .detach();
}
"#;
        assert!(
            nsh_host_backend_awaited_by_foreground_tasks(good_offloaded).is_empty(),
            "Tokio-offloaded calls, strings, and comments must not be flagged"
        );
    }

    #[test]
    fn workflow_flowchart_mutations_detach_tokio_tasks() {
        let source = include_str!("workflow_flowchart.rs");
        let production = strip_cfg_test_section(source);
        let helper = production
            .split_once("fn run_workflow_mutation<")
            .and_then(|(_, tail)| tail.split_once("\n/// Outbound events"))
            .map(|(body, _)| body)
            .expect("run_workflow_mutation should remain inspectable");
        assert!(
            helper.contains("gpui_tokio::Tokio::spawn") && helper.contains(".detach();"),
            "run_workflow_mutation must detach its Tokio task so dropping a GPUI task cannot abort an in-flight workflow mutation"
        );
    }

    #[gpui::test]
    fn nsh_host_env_detects_window_change_across_reopened_windows(cx: &mut gpui::TestAppContext) {
        struct ProbeView;
        impl gpui::Render for ProbeView {
            fn render(
                &mut self,
                _window: &mut gpui::Window,
                _cx: &mut gpui::Context<Self>,
            ) -> impl gpui::IntoElement {
                gpui::div()
            }
        }

        cx.update(gpui_component::init);
        let first_window = cx.add_window(|_, _| ProbeView);
        let mut env = first_window
            .update(cx, |_, window, cx| {
                let mut env = NshHostEnv::capture(false, false, cx);
                env.window_id = Some(window.window_handle().window_id());
                assert!(!env.needs_window_reset(window));
                assert!(!env.needs_host_reset(window, cx));
                env
            })
            .expect("first window should capture NshHostEnv");

        let second_window = cx.add_window(|_, _| ProbeView);
        second_window
            .update(cx, |_, window, cx| {
                assert!(env.needs_window_reset(window));
                assert!(env.needs_host_reset(window, cx));
                env.window_id = Some(window.window_handle().window_id());
                assert!(!env.needs_window_reset(window));
            })
            .expect("second window should detect stale window_id");
    }
}
