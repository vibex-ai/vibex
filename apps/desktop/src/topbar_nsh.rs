//! Shared Native Shell (`nsh`) host adapter for the three Vibex desktop topbar
//! surfaces: Global Search, Remote Instances / Runtime Manager, and Mobile
//! Device Pairing.
//!
//! Centralizes theme palette projection, NSH CSS-variable overrides, live font
//! family/scale syncing, Linux `TextSystem` font reload detection, and
//! 10-language locale propagation so all three surfaces stay visually unified
//! and react instantaneously to appearance, font, theme, and language changes.

use std::sync::Arc;

use gpui::{AppContext as _, Context, Entity, Hsla, Task, Window};
use gpui_component::ActiveTheme as _;
use vibex_topbar_ui::{
    GlobalSearchBridge, GlobalSearchSnapshot, RuntimeManagerBridge, RuntimeManagerSnapshot,
    ThemeRgba, TopbarAppearance, TopbarLocale, TopbarThemePalette,
};

use crate::locale;

/// Mounted Native Shell (`nsh`) host for the Global Search overlay.
pub(crate) struct GlobalSearchNshHost {
    pub(crate) view: Entity<nsh_platform_gpui::AppView>,
    pub(crate) bridge: Arc<GlobalSearchBridge>,
    pub(crate) env: TopbarNshEnv,
    pub(crate) last_snapshot: GlobalSearchSnapshot,
    pub(crate) _command_task: Task<()>,
}

/// Mounted Native Shell (`nsh`) host for the Remote Instances popover.
pub(crate) struct RuntimeManagerNshHost {
    pub(crate) view: Entity<nsh_platform_gpui::AppView>,
    pub(crate) bridge: Arc<RuntimeManagerBridge>,
    pub(crate) env: TopbarNshEnv,
    pub(crate) last_snapshot: RuntimeManagerSnapshot,
    pub(crate) _command_task: Task<()>,
}

/// Tracked host environment state used to dirty-gate `AppView` updates and
/// trigger NSH snapshot refreshes only when theme, font, or locale actually changes.
pub(crate) struct TopbarNshEnv {
    pub(crate) last_dark: bool,
    pub(crate) last_theme_overrides: Option<String>,
    pub(crate) last_font_scale: f32,
    pub(crate) last_nsh_locale: Option<nsh_core::platform::Locale>,
    pub(crate) last_locale: TopbarLocale,
    pub(crate) last_appearance: TopbarAppearance,
    pub(crate) text_system_font_count: usize,
    pub(crate) revision: u64,
}

impl TopbarNshEnv {
    /// Returns true if GPUI's `TextSystem` loaded new fonts (e.g. Linux system
    /// font switch) and the embedded NSH host should be recreated to refresh its
    /// font table.
    pub(crate) fn needs_font_table_reset<T>(&self, cx: &Context<T>) -> bool {
        cx.text_system().all_font_names().len() != self.text_system_font_count
    }

    /// Synchronize dark/light appearance, theme CSS overrides, font scale, and
    /// locale onto an existing `nsh_platform_gpui::AppView`.
    ///
    /// Returns `true` if any environment property changed and callers should
    /// push a fresh snapshot to their bridge.
    pub(crate) fn sync<T>(
        &mut self,
        nsh_view: &Entity<nsh_platform_gpui::AppView>,
        reduced_motion: bool,
        cx: &mut Context<T>,
    ) -> bool {
        let is_dark = cx.theme().is_dark();
        let topbar_locale = TopbarLocale::from_shared(locale::shared_locale());
        let appearance = current_topbar_appearance(reduced_motion, cx);
        let font_scale = appearance.ui_font_scale();
        let nsh_locale = topbar_locale_to_nsh_locale(topbar_locale);
        let theme_overrides_json = build_topbar_nsh_theme_overrides_json(&appearance, cx);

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

        if self.last_locale != topbar_locale {
            self.last_locale = topbar_locale;
            changed = true;
        }

        if self.last_appearance != appearance {
            self.last_appearance = appearance;
            changed = true;
        }

        changed
    }

    pub(crate) fn next_revision(&mut self) -> u64 {
        self.revision = self.revision.saturating_add(1);
        self.revision
    }
}

/// Mount an inline NSH root component (`GlobalSearchRoot`, `RuntimeManagerRoot`,
/// or `MobilePairingRoot`) inside a GPUI `AppView` with full theme, font, and
/// locale wiring.
pub(crate) fn mount_topbar_nsh_view<C, B, T>(
    app_id: &'static str,
    bridge: Arc<B>,
    reduced_motion: bool,
    window: &mut Window,
    cx: &mut Context<T>,
) -> (Entity<nsh_platform_gpui::AppView>, TopbarNshEnv)
where
    C: nsh_core::prelude::Component<Props = ()> + 'static,
    B: Send + Sync + 'static,
{
    let text_system_font_count = cx.text_system().all_font_names().len();
    let is_dark = cx.theme().is_dark();
    let topbar_locale = TopbarLocale::from_shared(locale::shared_locale());
    let appearance = current_topbar_appearance(reduced_motion, cx);
    let font_scale = appearance.ui_font_scale();
    let nsh_locale = topbar_locale_to_nsh_locale(topbar_locale);
    let theme_overrides_json = build_topbar_nsh_theme_overrides_json(&appearance, cx);

    let nsh_appearance = if is_dark {
        nsh_platform_gpui::Appearance::Dark
    } else {
        nsh_platform_gpui::Appearance::Light
    };

    let options = nsh_platform_gpui::AppOptions {
        inline_root: true,
        app_id: app_id.to_owned(),
        appearance: nsh_appearance,
        context: nsh_core::element::EngineContext::default().with(bridge),
        ..Default::default()
    };

    let overrides_init = theme_overrides_json.clone();
    let nsh_view = cx.new(|cx| {
        let view = nsh_platform_gpui::AppView::new(options, window, cx);
        let mut root = nsh_platform_gpui::Root::of::<C>().app_id(app_id);
        if let Ok(tokens) = nsh_base::tokens_of(None) {
            root = root.tokens(tokens);
        }
        view.load(nsh_platform_gpui::App::Rust(root));
        let _ = view.set_theme_overrides(Some(&overrides_init), cx);
        view.set_font_scale(Some(font_scale), cx);
        view.set_locale(nsh_locale, cx);
        view
    });

    let env = TopbarNshEnv {
        last_dark: is_dark,
        last_theme_overrides: Some(theme_overrides_json),
        last_font_scale: font_scale,
        last_nsh_locale: nsh_locale,
        last_locale: topbar_locale,
        last_appearance: appearance,
        text_system_font_count,
        revision: 1,
    };

    (nsh_view, env)
}

pub(crate) fn current_topbar_locale() -> TopbarLocale {
    TopbarLocale::from_shared(locale::shared_locale())
}

pub(crate) fn current_topbar_appearance<T>(
    reduced_motion: bool,
    cx: &Context<T>,
) -> TopbarAppearance {
    let t = cx.theme();
    let iface_px = f32::from(t.font_size).round().clamp(11.0, 22.0) as u16;
    let mono_px = f32::from(t.mono_font_size).round().clamp(10.0, 22.0) as u16;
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
    TopbarAppearance {
        interface_font_size_px: iface_px,
        code_font_size_px: mono_px,
        window_scale_percent: 100,
        ui_font_family,
        code_font_family,
        reduced_motion,
    }
}

pub(crate) fn build_topbar_theme_palette<T>(cx: &Context<T>) -> TopbarThemePalette {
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

    TopbarThemePalette {
        dark: is_dark,
        canvas_bg: hsla_to_theme_rgba(t.background),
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
    }
}

fn topbar_locale_to_nsh_locale(locale: TopbarLocale) -> Option<nsh_core::platform::Locale> {
    nsh_core::platform::Locale::parse(locale.bcp47())
}

fn hsla_to_theme_rgba(color: Hsla) -> ThemeRgba {
    let rgba: gpui::Rgba = color.into();
    let r = (rgba.r.clamp(0.0, 1.0) * 255.0).round() as u32;
    let g = (rgba.g.clamp(0.0, 1.0) * 255.0).round() as u32;
    let b = (rgba.b.clamp(0.0, 1.0) * 255.0).round() as u32;
    let a = (rgba.a.clamp(0.0, 1.0) * 255.0).round() as u32;
    ThemeRgba((r << 24) | (g << 16) | (b << 8) | a)
}

fn hsla_to_css_hex(color: Hsla) -> String {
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

fn build_topbar_nsh_theme_overrides_json<T>(
    appearance: &TopbarAppearance,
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
        serde_json::Value::String(hsla_to_css_hex(t.border)),
    );
    theme.insert(
        "input".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.input)),
    );
    theme.insert(
        "ring".to_string(),
        serde_json::Value::String(hsla_to_css_hex(t.ring)),
    );

    let sans = t.font_family.as_ref().trim();
    if !sans.is_empty() && !sans.eq_ignore_ascii_case(".SystemUIFont") {
        theme.insert(
            "font-sans".to_string(),
            serde_json::Value::String(sans.to_string()),
        );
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
