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

use std::sync::Arc;

use gpui::{AppContext as _, Context, Entity, Hsla, Task, Window};
use gpui_component::ActiveTheme as _;
use vibex_nsh_ui::{NshBridge, NshLocale, NshThemePalette, NshUiAppearance, ThemeRgba};

use crate::locale;

/// Tracked host environment state used to dirty-gate `AppView` updates and
/// trigger NSH snapshot refreshes only when theme, font, scale, or locale
/// actually changes.
pub struct NshHostEnv {
    pub last_dark: bool,
    pub last_theme_overrides: Option<String>,
    pub last_ui_scale: f32,
    pub last_font_scale: f32,
    pub last_nsh_locale: Option<nsh_core::platform::Locale>,
    pub last_locale: NshLocale,
    pub last_appearance: NshUiAppearance,
    pub text_system_font_count: usize,
    pub revision: u64,
    pub borderless: bool,
}

impl NshHostEnv {
    /// Returns `true` if GPUI's `TextSystem` loaded new fonts (e.g. Linux system
    /// font switch) and the embedded NSH host should be recreated to refresh its
    /// font table.
    pub fn needs_font_table_reset<T>(&self, cx: &Context<T>) -> bool {
        cx.text_system().all_font_names().len() != self.text_system_font_count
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
        let active_locale = current_nsh_locale();
        let appearance = current_nsh_appearance(reduced_motion, cx);
        let ui_scale = appearance.ui_scale();
        let font_scale = appearance.font_scale();
        let nsh_locale = active_locale.to_nsh_locale();
        let theme_overrides_json = build_nsh_theme_overrides_json(&appearance, self.borderless, cx);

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

        if self.last_theme_overrides.as_deref() != Some(theme_overrides_json.as_str()) {
            self.last_theme_overrides = Some(theme_overrides_json.clone());
            changed = true;
            nsh_view.update(cx, |v, cx| {
                let _ = v.set_theme_overrides(Some(&theme_overrides_json), cx);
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
    let text_system_font_count = cx.text_system().all_font_names().len();
    let is_dark = cx.theme().is_dark();
    let active_locale = current_nsh_locale();
    let appearance = current_nsh_appearance(reduced_motion, cx);
    let ui_scale = appearance.ui_scale();
    let font_scale = appearance.font_scale();
    let nsh_locale = active_locale.to_nsh_locale();
    let theme_overrides_json = build_nsh_theme_overrides_json(&appearance, borderless, cx);

    let nsh_appearance = if is_dark {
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

    let overrides_init = theme_overrides_json.clone();
    let nsh_view = cx.new(|cx| {
        let view = nsh_platform_gpui::AppView::new(options, window, cx);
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

    let env = NshHostEnv {
        last_dark: is_dark,
        last_theme_overrides: Some(theme_overrides_json),
        last_ui_scale: ui_scale,
        last_font_scale: font_scale,
        last_nsh_locale: nsh_locale,
        last_locale: active_locale,
        last_appearance: appearance,
        text_system_font_count,
        revision: 1,
        borderless,
    };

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
pub fn elevated_popover_surface<T>(cx: &Context<T>) -> Hsla {
    let t = cx.theme();
    if t.is_dark() {
        crate::motion::mix(t.popover, t.foreground, 0.045)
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

/// Convert a GPUI `Hsla` color into `#rrggbb` (or `#rrggbbaa` when translucent).
pub fn hsla_to_css_hex(color: Hsla) -> String {
    let rgba: gpui::Rgba = color.into();
    let r = (rgba.r.clamp(0.0, 1.0) * 255.0).round() as u8;
    let g = (rgba.g.clamp(0.0, 1.0) * 255.0).round() as u8;
    let b = (rgba.b.clamp(0.0, 1.0) * 255.0).round() as u8;
    let a = (rgba.a.clamp(0.0, 1.0) * 255.0).round() as u8;
    if a >= 254 {
        format!("#{r:02x}{g:02x}{b:02x}")
    } else {
        format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
    }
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
    let t = cx.theme();
    let is_dark = t.is_dark();
    let mut theme = serde_json::Map::new();
    theme.insert(
        "background".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.background)),
    );
    theme.insert(
        "foreground".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.foreground)),
    );
    theme.insert(
        "card".to_string(),
        serde_json::Value::String(hsla_to_css_hex(crate::theme::module_surface(is_dark))),
    );
    theme.insert(
        "card-foreground".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.foreground)),
    );
    theme.insert(
        "popover".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.popover)),
    );
    theme.insert(
        "popover-foreground".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.popover_foreground)),
    );
    theme.insert(
        "primary".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.primary)),
    );
    theme.insert(
        "primary-foreground".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.primary_foreground)),
    );
    theme.insert(
        "secondary".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.secondary)),
    );
    theme.insert(
        "secondary-foreground".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.secondary_foreground)),
    );
    theme.insert(
        "muted".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.muted)),
    );
    theme.insert(
        "muted-foreground".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.muted_foreground)),
    );
    theme.insert(
        "accent".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.accent)),
    );
    theme.insert(
        "accent-foreground".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.accent_foreground)),
    );
    theme.insert(
        "destructive".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.danger)),
    );
    theme.insert(
        "destructive-foreground".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.danger_foreground)),
    );
    theme.insert(
        "border".to_string(),
        serde_json::Value::String(if borderless {
            "transparent".to_string()
        } else {
            hsla_to_css_hex(t.border)
        }),
    );
    theme.insert(
        "input".to_string(),
        serde_json::Value::String(hsla_to_css_hex(if borderless {
            crate::theme::semantic_color("composer-surface", is_dark)
        } else {
            t.input
        })),
    );
    theme.insert(
        "ring".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.ring)),
    );
    theme.insert(
        "sidebar".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.sidebar)),
    );
    theme.insert(
        "sidebar-foreground".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.sidebar_foreground)),
    );

    if let Some(sans) = appearance.ui_font_family.as_deref()
        && !sans.trim().is_empty()
    {
        theme.insert(
            "font-sans".to_string(),
            serde_json::Value::String(sans.trim().to_string()),
        );
    } else {
        let sans = t.font_family.as_ref().trim();
        if !sans.is_empty() && !sans.eq_ignore_ascii_case(".SystemUIFont") {
            theme.insert(
                "font-sans".to_string(),
                serde_json::Value::String(sans.to_string()),
            );
        }
    }

    if let Some(mono) = appearance.code_font_family.as_deref()
        && !mono.trim().is_empty()
    {
        theme.insert(
            "font-mono".to_string(),
            serde_json::Value::String(mono.trim().to_string()),
        );
    }

    serde_json::json!({
        "cssVars": {
            "theme": theme,
        }
    })
    .to_string()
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
}
