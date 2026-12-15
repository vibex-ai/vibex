//! Semantic color tokens and borderless tonal surface hierarchy for the NSH
//! desktop Settings surface.
//!
//! All surface steps are computed as opaque sRGB interpolations (`mix_hsla`) so
//! cards, recessed tracks, raised controls, and modals separate cleanly across
//! all 36 bundled light and dark themes with zero 1px borders or hairline rules.

use nsh_core::prelude::*;

/// Packed 0xRRGGBBAA color transferred from the desktop GPUI theme into NSH.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ThemeRgba(pub u32);

/// Full semantic palette snapshot derived from the active desktop theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SettingsThemePalette {
    pub dark: bool,
    pub canvas_bg: ThemeRgba,
    pub sidebar_bg: ThemeRgba,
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

/// Choose a high-contrast foreground color (dark or near-white) for a solid fill.
#[inline]
pub fn contrast_fg(bg: Hsla) -> Hsla {
    let r: Rgba = bg.into();
    let luminance = 0.2126 * r.r + 0.7152 * r.g + 0.0722 * r.b;
    if luminance > 0.56 {
        rgb(0x0B0C0F).into()
    } else {
        rgb(0xFAFAFA).into()
    }
}

#[inline]
pub fn to_hsla(c: ThemeRgba) -> Hsla {
    rgba(c.0).into()
}

#[derive(Clone, Copy, PartialEq)]
pub struct SettingsTheme {
    pub dark: bool,
    pub canvas_bg: Hsla,
    pub sidebar_bg: Hsla,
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

impl SettingsTheme {
    pub fn from_palette(p: SettingsThemePalette) -> Self {
        Self {
            dark: p.dark,
            canvas_bg: to_hsla(p.canvas_bg),
            sidebar_bg: to_hsla(p.sidebar_bg),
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
                canvas_bg: rgb(0x0D0F14).into(),
                sidebar_bg: rgb(0x12151C).into(),
                surface_card: rgb(0x161922).into(),
                surface_tile: rgb(0x1E222E).into(),
                surface_elevated: rgb(0x232836).into(),
                surface_subtle: rgb(0x1A1E28).into(),
                surface_hover: rgba(0xFFFFFF12).into(),
                surface_active: rgba(0xFFFFFF1C).into(),
                pill_track: rgb(0x0F1219).into(),
                input_bg: rgb(0x10131A).into(),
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
                sidebar_bg: rgb(0xF6F7F9).into(),
                surface_card: rgb(0xF5F6F9).into(),
                surface_tile: rgb(0xFFFFFF).into(),
                surface_elevated: rgb(0xFFFFFF).into(),
                surface_subtle: rgb(0xEEF0F5).into(),
                surface_hover: rgba(0x0F172A0D).into(),
                surface_active: rgba(0x0F172A15).into(),
                pill_track: rgb(0xEAECEF).into(),
                input_bg: rgb(0xECEEF3).into(),
                fg: rgb(0x111827).into(),
                fg_secondary: rgb(0x4B5563).into(),
                fg_muted: rgb(0x6B7280).into(),
                primary: rgb(0x2563EB).into(),
                primary_fg: rgb(0xFFFFFF).into(),
                info: rgb(0x2563EB).into(),
                success: rgb(0x059669).into(),
                warning: rgb(0xD97706).into(),
                danger: rgb(0xDC2626).into(),
            }
        }
    }

    /// Resolve theme tokens from the latest snapshot palette (falling back to
    /// built-in dark/light defaults before the first host palette push).
    pub fn from_snapshot(dark_mode: bool, palette: Option<SettingsThemePalette>) -> Self {
        palette
            .map(Self::from_palette)
            .unwrap_or_else(|| Self::for_mode(dark_mode))
    }

    /// Recessed track color for segmented controls and switch tracks.
    ///
    /// Adapts whether the control sits directly on `canvas_bg` or inside a
    /// `surface_card` plate so it always reads as a crisp borderless color block.
    pub fn segmented_track(&self, on_card: bool) -> Hsla {
        if on_card {
            if self.dark {
                mix_hsla(self.surface_card, self.canvas_bg, 0.55)
            } else {
                mix_hsla(self.surface_card, self.fg, 0.065)
            }
        } else if self.dark {
            mix_hsla(self.canvas_bg, self.fg, 0.07)
        } else {
            mix_hsla(self.canvas_bg, self.fg, 0.055)
        }
    }

    /// Recessed field fill that remains distinct on `surface_card` or `surface_elevated`.
    pub fn field_bg(&self, on_elevated: bool) -> Hsla {
        if on_elevated {
            if self.dark {
                mix_hsla(self.surface_elevated, self.canvas_bg, 0.52)
            } else {
                mix_hsla(self.surface_elevated, self.fg, 0.055)
            }
        } else if self.dark {
            mix_hsla(self.surface_card, self.canvas_bg, 0.50)
        } else {
            mix_hsla(self.surface_card, self.fg, 0.05)
        }
    }

    /// Raised solid tile fill inside a `surface_card` (e.g., nested list item or sub-card).
    pub fn nested_tile_bg(&self) -> Hsla {
        if self.dark {
            mix_hsla(self.surface_card, self.fg, 0.05)
        } else {
            self.surface_tile
        }
    }

    /// Soft tinted surface for callouts, alerts, and search-result row highlights.
    pub fn tinted_surface(&self, accent: Hsla) -> Hsla {
        mix_hsla(
            self.surface_card,
            accent,
            if self.dark { 0.14 } else { 0.09 },
        )
    }

    /// Subtle row highlight used when jumping to a setting from search.
    pub fn search_highlight_bg(&self) -> Hsla {
        mix_hsla(
            self.surface_card,
            self.primary,
            if self.dark { 0.22 } else { 0.13 },
        )
    }

    /// Modal backdrop scrim.
    pub fn modal_scrim(&self) -> Hsla {
        if self.dark {
            rgba(0x00000099).into()
        } else {
            rgba(0x0F172A55).into()
        }
    }
}
