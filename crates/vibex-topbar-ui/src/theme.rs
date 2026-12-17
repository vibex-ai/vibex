//! Shared borderless tonal color-block theme, locale, and appearance contracts
//! for the Vibex desktop topbar NSH surfaces (Global Search, Remote Instances,
//! and Mobile Device Pairing).

use nsh_core::prelude::*;

/// Packed `0xRRGGBBAA` color mirrored across the GPUI → NSH bridge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ThemeRgba(pub u32);

/// Locale mirrored from the host desktop application across all 10 shipped languages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TopbarLocale {
    #[default]
    En,
    ZhCn,
    ZhTw,
    Ja,
    Ko,
    De,
    Fr,
    Es,
    PtBr,
    Ru,
}

impl TopbarLocale {
    pub const fn from_shared(locale: vibex_ui::locale::Locale) -> Self {
        match locale {
            vibex_ui::locale::Locale::En => Self::En,
            vibex_ui::locale::Locale::ZhCn => Self::ZhCn,
            vibex_ui::locale::Locale::ZhTw => Self::ZhTw,
            vibex_ui::locale::Locale::Ja => Self::Ja,
            vibex_ui::locale::Locale::Ko => Self::Ko,
            vibex_ui::locale::Locale::De => Self::De,
            vibex_ui::locale::Locale::Fr => Self::Fr,
            vibex_ui::locale::Locale::Es => Self::Es,
            vibex_ui::locale::Locale::PtBr => Self::PtBr,
            vibex_ui::locale::Locale::Ru => Self::Ru,
        }
    }

    pub const fn shared(self) -> vibex_ui::locale::Locale {
        match self {
            Self::En => vibex_ui::locale::Locale::En,
            Self::ZhCn => vibex_ui::locale::Locale::ZhCn,
            Self::ZhTw => vibex_ui::locale::Locale::ZhTw,
            Self::Ja => vibex_ui::locale::Locale::Ja,
            Self::Ko => vibex_ui::locale::Locale::Ko,
            Self::De => vibex_ui::locale::Locale::De,
            Self::Fr => vibex_ui::locale::Locale::Fr,
            Self::Es => vibex_ui::locale::Locale::Es,
            Self::PtBr => vibex_ui::locale::Locale::PtBr,
            Self::Ru => vibex_ui::locale::Locale::Ru,
        }
    }

    /// Translate product copy for the active locale, falling back through the
    /// shared `vibex-locale` table for non-EN/ZH languages.
    pub fn tr(self, en: &'static str, zh_cn: &'static str, zh_tw: &'static str) -> &'static str {
        match self {
            Self::En => en,
            Self::ZhCn => zh_cn,
            Self::ZhTw => zh_tw,
            other => {
                let shared = vibex_ui::locale_copy::localized(other.shared(), en);
                if shared.is_empty() { en } else { shared }
            }
        }
    }

    pub fn tr_fmt(
        self,
        en: &'static str,
        zh_cn: &'static str,
        zh_tw: &'static str,
        args: &[(&str, String)],
    ) -> String {
        let mut rendered = self.tr(en, zh_cn, zh_tw).to_string();
        for (key, value) in args {
            rendered = rendered.replace(&format!("{{{key}}}"), value);
        }
        rendered
    }

    pub const fn bcp47(self) -> &'static str {
        match self {
            Self::En => "en-US",
            Self::ZhCn => "zh-CN",
            Self::ZhTw => "zh-TW",
            Self::Ja => "ja-JP",
            Self::Ko => "ko-KR",
            Self::De => "de-DE",
            Self::Fr => "fr-FR",
            Self::Es => "es-ES",
            Self::PtBr => "pt-BR",
            Self::Ru => "ru-RU",
        }
    }
}

/// Active typography and motion appearance pushed from the desktop host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TopbarAppearance {
    pub interface_font_size_px: u16,
    pub code_font_size_px: u16,
    pub window_scale_percent: u16,
    pub ui_font_family: Option<String>,
    pub code_font_family: Option<String>,
    pub reduced_motion: bool,
}

impl Default for TopbarAppearance {
    fn default() -> Self {
        Self {
            interface_font_size_px: 14,
            code_font_size_px: 13,
            window_scale_percent: 100,
            ui_font_family: None,
            code_font_family: None,
            reduced_motion: false,
        }
    }
}

impl TopbarAppearance {
    pub fn ui_font_scale(&self) -> f32 {
        self.font_scale() * self.ui_scale()
    }

    /// Proportional interface zoom factor for `nsh_platform_gpui::AppView::set_ui_scale`.
    pub fn ui_scale(&self) -> f32 {
        (self.window_scale_percent.clamp(75, 200) as f32) / 100.0
    }

    /// Relative typography scale for `nsh_platform_gpui::AppView::set_font_scale`
    /// when paired with [`Self::ui_scale`].
    pub fn font_scale(&self) -> f32 {
        (self.interface_font_size_px.clamp(11, 22) as f32) / 14.0
    }

    pub fn ui_font_shared(&self) -> Option<SharedString> {
        self.ui_font_family
            .as_deref()
            .map(str::trim)
            .filter(|f| !f.is_empty())
            .map(|f| SharedString::from(f.to_string()))
    }

    pub fn code_font_shared(&self) -> Option<SharedString> {
        self.code_font_family
            .as_deref()
            .map(str::trim)
            .filter(|f| !f.is_empty())
            .map(|f| SharedString::from(f.to_string()))
    }
}

/// Active theme palette pushed from `cx.theme()` so embedded NSH topbar
/// surfaces match every bundled & custom Vibex desktop theme seamlessly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TopbarThemePalette {
    pub dark: bool,
    pub canvas_bg: ThemeRgba,
    pub surface_card: ThemeRgba,
    pub surface_tile: ThemeRgba,
    pub surface_elevated: ThemeRgba,
    pub surface_subtle: ThemeRgba,
    pub surface_hover: ThemeRgba,
    pub surface_active: ThemeRgba,
    pub pill_track: ThemeRgba,
    pub input_bg: ThemeRgba,
    pub fg: ThemeRgba,
    pub fg_secondary: ThemeRgba,
    pub fg_muted: ThemeRgba,
    pub primary: ThemeRgba,
    pub primary_fg: ThemeRgba,
    pub info: ThemeRgba,
    pub success: ThemeRgba,
    pub warning: ThemeRgba,
    pub danger: ThemeRgba,
}

#[inline]
pub fn with_alpha(color: Hsla, alpha: f32) -> Hsla {
    Hsla {
        a: alpha.clamp(0.0, 1.0),
        ..color
    }
}

/// Linearly interpolate between two `Hsla` colors in sRGB space so tonal
/// surfaces stay opaque and consistent across all bundled light/dark themes.
#[inline]
pub fn mix_hsla(a: Hsla, b: Hsla, t: f32) -> Hsla {
    let t = t.clamp(0.0, 1.0);
    let ra: Rgba = a.into();
    let rb: Rgba = b.into();
    Rgba {
        r: ra.r + (rb.r - ra.r) * t,
        g: ra.g + (rb.g - ra.g) * t,
        b: ra.b + (rb.b - ra.b) * t,
        a: ra.a + (rb.a - ra.a) * t,
    }
    .into()
}

/// Pick crisp high-contrast foreground text on a solid accent fill.
#[inline]
pub fn contrast_fg(bg: Hsla) -> Hsla {
    let rgba: Rgba = bg.into();
    let lum = 0.2126 * rgba.r + 0.7152 * rgba.g + 0.0722 * rgba.b;
    if lum > 0.56 {
        rgb(0x0B0C0F).into()
    } else {
        rgb(0xFFFFFF).into()
    }
}

#[inline]
fn to_hsla(c: ThemeRgba) -> Hsla {
    rgba(c.0).into()
}

/// Resolved semantic color tokens for borderless tonal color-block rendering.
#[derive(Clone, Copy, PartialEq)]
pub struct TopbarTheme {
    pub dark: bool,
    pub canvas_bg: Hsla,
    pub surface_card: Hsla,
    pub surface_tile: Hsla,
    pub surface_elevated: Hsla,
    pub surface_subtle: Hsla,
    pub surface_hover: Hsla,
    pub surface_active: Hsla,
    pub pill_track: Hsla,
    pub input_bg: Hsla,
    pub fg: Hsla,
    pub fg_secondary: Hsla,
    pub fg_muted: Hsla,
    pub primary: Hsla,
    pub primary_fg: Hsla,
    pub info: Hsla,
    pub success: Hsla,
    pub warning: Hsla,
    pub danger: Hsla,
}

impl TopbarTheme {
    pub fn from_optional(palette: Option<TopbarThemePalette>, dark: bool) -> Self {
        palette
            .map(Self::from_palette)
            .unwrap_or_else(|| Self::for_mode(dark))
    }

    pub fn from_palette(p: TopbarThemePalette) -> Self {
        Self {
            dark: p.dark,
            canvas_bg: to_hsla(p.canvas_bg),
            surface_card: to_hsla(p.surface_card),
            surface_tile: to_hsla(p.surface_tile),
            surface_elevated: to_hsla(p.surface_elevated),
            surface_subtle: to_hsla(p.surface_subtle),
            surface_hover: to_hsla(p.surface_hover),
            surface_active: to_hsla(p.surface_active),
            pill_track: to_hsla(p.pill_track),
            input_bg: to_hsla(p.input_bg),
            fg: to_hsla(p.fg),
            fg_secondary: to_hsla(p.fg_secondary),
            fg_muted: to_hsla(p.fg_muted),
            primary: to_hsla(p.primary),
            primary_fg: to_hsla(p.primary_fg),
            info: to_hsla(p.info),
            success: to_hsla(p.success),
            warning: to_hsla(p.warning),
            danger: to_hsla(p.danger),
        }
    }

    pub fn for_mode(dark: bool) -> Self {
        if dark {
            Self {
                dark: true,
                canvas_bg: rgb(0x0B0C0F).into(),
                surface_card: rgb(0x13151B).into(),
                surface_tile: rgb(0x181B23).into(),
                surface_elevated: rgb(0x14171E).into(),
                surface_subtle: rgba(0xFFFFFF0C).into(),
                surface_hover: rgba(0xFFFFFF12).into(),
                surface_active: rgba(0xFFFFFF1C).into(),
                pill_track: rgba(0xFFFFFF0F).into(),
                input_bg: rgb(0x1B1F29).into(),
                fg: rgb(0xF4F5F7).into(),
                fg_secondary: rgb(0xC5CAD3).into(),
                fg_muted: rgb(0x88909E).into(),
                primary: rgb(0x60A5FA).into(),
                primary_fg: rgb(0x09090B).into(),
                info: rgb(0x60A5FA).into(),
                success: rgb(0x34D399).into(),
                warning: rgb(0xFBBF24).into(),
                danger: rgb(0xF87171).into(),
            }
        } else {
            Self {
                dark: false,
                canvas_bg: rgb(0xFFFFFF).into(),
                surface_card: rgb(0xF5F7FA).into(),
                surface_tile: rgb(0xFFFFFF).into(),
                surface_elevated: rgb(0xFFFFFF).into(),
                surface_subtle: rgb(0xF0F2F6).into(),
                surface_hover: rgba(0x0F172A0E).into(),
                surface_active: rgba(0x0F172A16).into(),
                pill_track: rgba(0x0F172A0C).into(),
                input_bg: rgb(0xF3F5F8).into(),
                fg: rgb(0x111318).into(),
                fg_secondary: rgb(0x3F4552).into(),
                fg_muted: rgb(0x6E7685).into(),
                primary: rgb(0x2563EB).into(),
                primary_fg: rgb(0xFFFFFF).into(),
                info: rgb(0x2563EB).into(),
                success: rgb(0x059669).into(),
                warning: rgb(0xD97706).into(),
                danger: rgb(0xDC2626).into(),
            }
        }
    }

    /// Shell background for floating topbar overlays / popovers / modals.
    #[inline]
    pub fn shell_bg(&self) -> Hsla {
        self.surface_elevated
    }

    /// Grouped section card sitting inside `shell_bg`.
    #[inline]
    pub fn card_bg(&self) -> Hsla {
        if self.dark {
            mix_hsla(self.surface_elevated, self.fg, 0.045)
        } else {
            self.surface_card
        }
    }

    /// Raised inner tile sitting inside a `card_bg` block.
    #[inline]
    pub fn tile_bg(&self) -> Hsla {
        if self.dark {
            mix_hsla(self.surface_elevated, self.fg, 0.08)
        } else {
            self.surface_tile
        }
    }

    /// Recessed track fill for segmented controls, adapting to whether the track
    /// sits directly on `shell_bg` or nested inside a `card_bg` plate.
    #[inline]
    pub fn segmented_track(&self, on_card: bool) -> Hsla {
        if on_card {
            if self.dark {
                mix_hsla(self.card_bg(), self.canvas_bg, 0.55)
            } else {
                mix_hsla(self.card_bg(), self.fg, 0.055)
            }
        } else if self.dark {
            mix_hsla(self.shell_bg(), self.canvas_bg, 0.45)
        } else {
            self.card_bg()
        }
    }

    /// Recessed tonal fill for borderless inputs.
    #[inline]
    pub fn recessed_input_bg(&self, on_card: bool) -> Hsla {
        if on_card {
            if self.dark {
                mix_hsla(self.card_bg(), self.canvas_bg, 0.48)
            } else {
                self.surface_tile
            }
        } else if self.dark {
            mix_hsla(self.shell_bg(), self.fg, 0.055)
        } else {
            self.card_bg()
        }
    }

    /// Soft tonal plate tinted by a semantic color (warning / danger / primary / success).
    #[inline]
    pub fn tinted_plate(&self, accent: Hsla) -> Hsla {
        mix_hsla(self.card_bg(), accent, if self.dark { 0.16 } else { 0.10 })
    }

    /// Subtle pill fill tinted by a semantic color.
    #[inline]
    pub fn status_pill_bg(&self, accent: Hsla) -> Hsla {
        with_alpha(accent, if self.dark { 0.17 } else { 0.12 })
    }

    /// Borderless tonal keycap chip background.
    #[inline]
    pub fn keycap_bg(&self) -> Hsla {
        if self.dark {
            mix_hsla(self.shell_bg(), self.fg, 0.09)
        } else {
            mix_hsla(self.shell_bg(), self.fg, 0.065)
        }
    }

    /// Tonal footer band sitting cleanly at the bottom of a floating surface.
    #[inline]
    pub fn footer_bg(&self) -> Hsla {
        if self.dark {
            mix_hsla(self.shell_bg(), self.canvas_bg, 0.35)
        } else {
            mix_hsla(self.shell_bg(), self.fg, 0.03)
        }
    }

    /// Active row highlight wash inside lists (Global Search, Runtime Manager).
    #[inline]
    pub fn selected_row_bg(&self) -> Hsla {
        mix_hsla(
            self.shell_bg(),
            self.primary,
            if self.dark { 0.18 } else { 0.10 },
        )
    }

    /// Hover row highlight wash inside lists.
    #[inline]
    pub fn hover_row_bg(&self) -> Hsla {
        if self.dark {
            mix_hsla(self.shell_bg(), self.fg, 0.065)
        } else {
            mix_hsla(self.shell_bg(), self.fg, 0.045)
        }
    }
}

/// Apply the user's configured UI font family onto a root NSH `View` if set.
pub fn apply_ui_font(mut el: View, appearance: &TopbarAppearance) -> View {
    if let Some(family) = appearance.ui_font_shared() {
        el = el.font_family(family);
    }
    el
}
