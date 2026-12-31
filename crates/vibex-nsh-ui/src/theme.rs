//! Shared semantic color tokens, appearance scaling, three-tier surface
//! hierarchy, and subtle 1px hairline border tokens for Vibex Native Shell
//! (`nsh`) surfaces.
//!
//! All tonal surface steps are computed as sRGB interpolations (`mix_hsla`) so
//! canvas grounds, cards, icon tiles, recessed fields, and floating overlays
//! separate cleanly across all bundled and custom light/dark themes.

use nsh_core::prelude::*;

/// Packed `0xRRGGBBAA` color transferred across host → NSH snapshot bridges.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ThemeRgba(pub u32);

impl ThemeRgba {
    #[inline]
    pub const fn from_rgba8(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self(((r as u32) << 24) | ((g as u32) << 16) | ((b as u32) << 8) | (a as u32))
    }

    #[inline]
    pub const fn from_rgb8(r: u8, g: u8, b: u8) -> Self {
        Self::from_rgba8(r, g, b, 255)
    }

    #[inline]
    pub const fn r(self) -> u8 {
        ((self.0 >> 24) & 0xFF) as u8
    }

    #[inline]
    pub const fn g(self) -> u8 {
        ((self.0 >> 16) & 0xFF) as u8
    }

    #[inline]
    pub const fn b(self) -> u8 {
        ((self.0 >> 8) & 0xFF) as u8
    }

    #[inline]
    pub const fn a(self) -> u8 {
        (self.0 & 0xFF) as u8
    }

    #[inline]
    pub fn to_hsla(self) -> Hsla {
        rgba(self.0).into()
    }
}

/// Active typography, interface zoom, and motion appearance pushed from a host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NshUiAppearance {
    pub interface_font_size_px: u16,
    pub code_font_size_px: u16,
    pub window_scale_percent: u16,
    pub ui_font_family: Option<String>,
    pub code_font_family: Option<String>,
    pub reduced_motion: bool,
}

impl Default for NshUiAppearance {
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

impl NshUiAppearance {
    /// Proportional interface zoom factor for `nsh_platform_gpui::AppView::set_ui_scale`.
    #[inline]
    pub fn ui_scale(&self) -> f32 {
        (f32::from(self.window_scale_percent.clamp(75, 200)) / 100.0).clamp(0.75, 2.0)
    }

    /// Relative typography scale for `nsh_platform_gpui::AppView::set_font_scale`
    /// when paired with [`Self::ui_scale`].
    #[inline]
    pub fn font_scale(&self) -> f32 {
        (f32::from(self.interface_font_size_px.clamp(11, 22)) / 14.0).clamp(0.75, 1.6)
    }

    /// Combined font × interface zoom scale factor for custom canvas sizing.
    #[inline]
    pub fn ui_font_scale(&self) -> f32 {
        self.font_scale() * self.ui_scale()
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

/// Full semantic palette snapshot derived from the active host theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NshThemePalette {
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
    pub chart_1: ThemeRgba,
    pub chart_2: ThemeRgba,
    pub chart_3: ThemeRgba,
    pub chart_4: ThemeRgba,
    pub chart_5: ThemeRgba,
    pub chart_6: ThemeRgba,
}

impl NshThemePalette {
    /// Built-in default palette for dark or light mode (used before the first
    /// host push and in standalone tests).
    pub const fn default_for_mode(dark: bool) -> Self {
        if dark {
            Self {
                dark: true,
                canvas_bg: ThemeRgba(0x0D0F_14FF),
                sidebar_bg: ThemeRgba(0x1215_1CFF),
                surface_card: ThemeRgba(0x1619_22FF),
                surface_tile: ThemeRgba(0x1E22_2EFF),
                surface_elevated: ThemeRgba(0x2328_36FF),
                surface_subtle: ThemeRgba(0x1A1E_28FF),
                surface_hover: ThemeRgba(0xFFFF_FF12),
                surface_active: ThemeRgba(0xFFFF_FF1C),
                pill_track: ThemeRgba(0x0F12_19FF),
                input_bg: ThemeRgba(0x1013_1AFF),
                fg: ThemeRgba(0xF4F5_F7FF),
                fg_secondary: ThemeRgba(0xC5CA_D3FF),
                fg_muted: ThemeRgba(0x8890_9EFF),
                primary: ThemeRgba(0x60A5_FAFF),
                primary_fg: ThemeRgba(0x0909_0BFF),
                info: ThemeRgba(0x60A5_FAFF),
                success: ThemeRgba(0x34D3_99FF),
                warning: ThemeRgba(0xFBBF_24FF),
                danger: ThemeRgba(0xF871_71FF),
                chart_1: ThemeRgba(0x60A5_FAFF),
                chart_2: ThemeRgba(0xA78B_FAFF),
                chart_3: ThemeRgba(0x38BD_F8FF),
                chart_4: ThemeRgba(0x34D3_99FF),
                chart_5: ThemeRgba(0xF59E_0BFF),
                chart_6: ThemeRgba(0xF472_B6FF),
            }
        } else {
            Self {
                dark: false,
                canvas_bg: ThemeRgba(0xFFFF_FFFF),
                sidebar_bg: ThemeRgba(0xF6F7_F9FF),
                surface_card: ThemeRgba(0xF5F6_F9FF),
                surface_tile: ThemeRgba(0xFFFF_FFFF),
                surface_elevated: ThemeRgba(0xFFFF_FFFF),
                surface_subtle: ThemeRgba(0xEEF0_F5FF),
                surface_hover: ThemeRgba(0x0F17_2A0D),
                surface_active: ThemeRgba(0x0F17_2A15),
                pill_track: ThemeRgba(0xEAEC_EFFF),
                input_bg: ThemeRgba(0xECEE_F3FF),
                fg: ThemeRgba(0x1118_27FF),
                fg_secondary: ThemeRgba(0x4B55_63FF),
                fg_muted: ThemeRgba(0x6B72_80FF),
                primary: ThemeRgba(0x2563_EBFF),
                primary_fg: ThemeRgba(0xFFFF_FFFF),
                info: ThemeRgba(0x2563_EBFF),
                success: ThemeRgba(0x0596_69FF),
                warning: ThemeRgba(0xD977_06FF),
                danger: ThemeRgba(0xDC26_26FF),
                chart_1: ThemeRgba(0x2563_EBFF),
                chart_2: ThemeRgba(0x7C3A_EDFF),
                chart_3: ThemeRgba(0x0284_C7FF),
                chart_4: ThemeRgba(0x0596_69FF),
                chart_5: ThemeRgba(0xD977_06FF),
                chart_6: ThemeRgba(0xDB27_77FF),
            }
        }
    }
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

/// Choose a crisp high-contrast foreground color (dark or near-white) for a solid fill.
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
    c.to_hsla()
}

/// Resolved semantic color tokens for three-tier surface hierarchy and
/// 1px soft hairline border rendering across light and dark modes.
#[derive(Clone, Copy, PartialEq)]
pub struct NshTheme {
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
    /// Tier 1 surface: crisp card face lifted above `canvas_bg`.
    pub card_surface: Hsla,
    /// Tier 1 hover surface for interactive workbench cards.
    pub card_hover_bg: Hsla,
    /// Tier 2 surface: icon tiles, inset slots, and nested interactive surfaces.
    pub tile_surface: Hsla,
    /// Subtle 1px hairline border framing cards and section panels.
    pub card_border: Hsla,
    /// Responsive 1px border highlight when hovering interactive cards.
    pub card_hover_border: Hsla,
    /// Crisp 1px inner hairline around icon tiles and nested inset slots.
    pub tile_border: Hsla,
    /// Subtle 1px structural divider (tab baseline, section separators, pagination rule).
    pub divider_border: Hsla,
    /// Subtle 1px outline around recessed text and search inputs.
    pub input_border: Hsla,
    /// Subtle 1px outline around secondary buttons and compact action controls.
    pub control_border: Hsla,
    pub fg: Hsla,
    pub fg_secondary: Hsla,
    pub fg_muted: Hsla,
    pub primary: Hsla,
    pub primary_fg: Hsla,
    pub info: Hsla,
    pub success: Hsla,
    pub warning: Hsla,
    pub danger: Hsla,
    pub chart_series: [Hsla; 6],
}

impl NshTheme {
    pub fn from_palette(p: NshThemePalette) -> Self {
        let canvas_bg = to_hsla(p.canvas_bg);
        let surface_card = to_hsla(p.surface_card);
        let surface_tile = to_hsla(p.surface_tile);
        let fg = to_hsla(p.fg);

        let (card_surface, card_hover_bg, tile_surface) = if p.dark {
            (
                mix_hsla(canvas_bg, fg, 0.048),
                mix_hsla(canvas_bg, fg, 0.072),
                mix_hsla(canvas_bg, fg, 0.088),
            )
        } else {
            let card = mix_hsla(surface_tile, surface_card, 0.14);
            (card, mix_hsla(card, fg, 0.024), mix_hsla(card, fg, 0.048))
        };

        let card_border = with_alpha(fg, if p.dark { 0.040 } else { 0.060 });
        let card_hover_border = with_alpha(fg, if p.dark { 0.105 } else { 0.135 });
        let tile_border = with_alpha(fg, if p.dark { 0.055 } else { 0.070 });
        let divider_border = with_alpha(fg, if p.dark { 0.052 } else { 0.062 });
        let input_border = with_alpha(fg, if p.dark { 0.060 } else { 0.082 });
        let control_border = with_alpha(fg, if p.dark { 0.065 } else { 0.088 });

        Self {
            dark: p.dark,
            canvas_bg,
            sidebar_bg: to_hsla(p.sidebar_bg),
            surface_card,
            surface_tile,
            surface_elevated: to_hsla(p.surface_elevated),
            surface_subtle: to_hsla(p.surface_subtle),
            surface_hover: to_hsla(p.surface_hover),
            surface_active: to_hsla(p.surface_active),
            pill_track: to_hsla(p.pill_track),
            input_bg: to_hsla(p.input_bg),
            card_surface,
            card_hover_bg,
            tile_surface,
            card_border,
            card_hover_border,
            tile_border,
            divider_border,
            input_border,
            control_border,
            fg,
            fg_secondary: to_hsla(p.fg_secondary),
            fg_muted: to_hsla(p.fg_muted),
            primary: to_hsla(p.primary),
            primary_fg: to_hsla(p.primary_fg),
            info: to_hsla(p.info),
            success: to_hsla(p.success),
            warning: to_hsla(p.warning),
            danger: to_hsla(p.danger),
            chart_series: [
                to_hsla(p.chart_1),
                to_hsla(p.chart_2),
                to_hsla(p.chart_3),
                to_hsla(p.chart_4),
                to_hsla(p.chart_5),
                to_hsla(p.chart_6),
            ],
        }
    }

    pub fn for_mode(dark: bool) -> Self {
        Self::from_palette(NshThemePalette::default_for_mode(dark))
    }

    /// Resolve theme tokens from an optional snapshot palette, falling back to
    /// built-in dark/light defaults before the first host palette push.
    pub fn from_snapshot(dark_mode: bool, palette: Option<NshThemePalette>) -> Self {
        palette
            .map(Self::from_palette)
            .unwrap_or_else(|| Self::for_mode(dark_mode))
    }

    /// Chart color by index (`0..6`, wrapping cleanly).
    #[inline]
    pub fn chart_color(&self, index: usize) -> Hsla {
        self.chart_series[index % self.chart_series.len()]
    }

    /// Whether elevated floating overlays (`surface_elevated`) render on a
    /// translucent frosted-glass surface.
    #[inline]
    pub fn is_frosted_elevated(&self) -> bool {
        self.surface_elevated.a < 0.99
    }

    /// Shell background for floating popovers, drawers, and modals.
    #[inline]
    pub fn shell_bg(&self) -> Hsla {
        self.surface_elevated
    }

    /// Grouped section card sitting inside a floating `shell_bg`.
    #[inline]
    pub fn elevated_card_bg(&self) -> Hsla {
        if self.is_frosted_elevated() {
            return with_alpha(self.fg, if self.dark { 0.055 } else { 0.04 });
        }
        if self.dark {
            mix_hsla(self.surface_elevated, self.fg, 0.045)
        } else {
            self.surface_card
        }
    }

    /// Recessed track color for segmented controls and switch tracks.
    ///
    /// Adapts whether the control sits directly on `canvas_bg` or inside a
    /// `surface_card` plate so it always reads as a crisp borderless color block.
    #[inline]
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
    #[inline]
    pub fn field_bg(&self, on_elevated: bool) -> Hsla {
        if on_elevated {
            if self.is_frosted_elevated() {
                return if self.dark {
                    with_alpha(rgb(0x000000).into(), 0.24)
                } else {
                    with_alpha(self.fg, 0.06)
                };
            }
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
    #[inline]
    pub fn nested_tile_bg(&self) -> Hsla {
        if self.dark {
            mix_hsla(self.surface_card, self.fg, 0.05)
        } else {
            self.surface_tile
        }
    }

    /// Soft tinted surface for callouts, alerts, and status banners.
    #[inline]
    pub fn tinted_surface(&self, accent: Hsla) -> Hsla {
        mix_hsla(
            self.surface_card,
            accent,
            if self.dark { 0.14 } else { 0.09 },
        )
    }

    /// Soft pill fill tinted by a semantic color.
    #[inline]
    pub fn status_pill_bg(&self, accent: Hsla) -> Hsla {
        with_alpha(accent, if self.dark { 0.17 } else { 0.12 })
    }

    /// Subtle row highlight used when jumping to a setting or search match.
    #[inline]
    pub fn search_highlight_bg(&self) -> Hsla {
        mix_hsla(
            self.surface_card,
            self.primary,
            if self.dark { 0.22 } else { 0.13 },
        )
    }

    /// Borderless tonal band for table column headers nested inside `surface_card`.
    #[inline]
    pub fn table_header_bg(&self) -> Hsla {
        mix_hsla(
            self.surface_card,
            self.fg,
            if self.dark { 0.05 } else { 0.04 },
        )
    }

    /// Borderless alternating tonal row fill nested inside `surface_card`.
    #[inline]
    pub fn table_zebra_bg(&self) -> Hsla {
        mix_hsla(
            self.surface_card,
            self.surface_tile,
            if self.dark { 0.45 } else { 0.62 },
        )
    }

    /// Active row highlight wash inside lists.
    #[inline]
    pub fn selected_row_bg(&self) -> Hsla {
        mix_hsla(
            self.surface_card,
            self.primary,
            if self.dark { 0.18 } else { 0.10 },
        )
    }

    /// Borderless tonal keycap chip background.
    #[inline]
    pub fn keycap_bg(&self) -> Hsla {
        if self.is_frosted_elevated() {
            return with_alpha(self.fg, if self.dark { 0.10 } else { 0.07 });
        }
        if self.dark {
            mix_hsla(self.surface_elevated, self.fg, 0.09)
        } else {
            mix_hsla(self.surface_elevated, self.fg, 0.065)
        }
    }

    /// Tonal footer band sitting cleanly at the bottom of a floating surface or modal.
    #[inline]
    pub fn footer_bg(&self) -> Hsla {
        if self.is_frosted_elevated() {
            return if self.dark {
                with_alpha(rgb(0x000000).into(), 0.16)
            } else {
                with_alpha(self.fg, 0.035)
            };
        }
        if self.dark {
            mix_hsla(self.surface_elevated, self.canvas_bg, 0.35)
        } else {
            mix_hsla(self.surface_elevated, self.fg, 0.03)
        }
    }

    /// Modal / drawer backdrop scrim.
    #[inline]
    pub fn modal_scrim(&self) -> Hsla {
        if self.dark {
            rgba(0x00000099).into()
        } else {
            rgba(0x0F172A55).into()
        }
    }

    /// Tinted accent fill for emphasized detail/hero commitment buttons.
    #[inline]
    pub fn accent_cta_bg(&self) -> Hsla {
        mix_hsla(
            self.canvas_bg,
            self.info,
            if self.dark { 0.20 } else { 0.11 },
        )
    }

    /// Hover fill for tinted accent commitment buttons.
    #[inline]
    pub fn accent_cta_hover_bg(&self) -> Hsla {
        mix_hsla(
            self.canvas_bg,
            self.info,
            if self.dark { 0.28 } else { 0.17 },
        )
    }

    /// Readable ink color paired with [`Self::accent_cta_bg`].
    #[inline]
    pub fn accent_cta_fg(&self) -> Hsla {
        if self.dark {
            mix_hsla(self.info, self.fg, 0.42)
        } else {
            self.info
        }
    }

    /// Delicate hairline framing [`Self::accent_cta_bg`].
    #[inline]
    pub fn accent_cta_border(&self) -> Hsla {
        with_alpha(self.info, if self.dark { 0.30 } else { 0.24 })
    }

    /// Tinted accent fill for active filter chips and quiet inline tabs.
    #[inline]
    pub fn chip_active_bg(&self) -> Hsla {
        mix_hsla(
            self.canvas_bg,
            self.info,
            if self.dark { 0.14 } else { 0.09 },
        )
    }

    /// Subtle hairline framing [`Self::chip_active_bg`].
    #[inline]
    pub fn chip_active_border(&self) -> Hsla {
        with_alpha(self.info, if self.dark { 0.20 } else { 0.18 })
    }

    /// Readable ink color paired with [`Self::chip_active_bg`].
    #[inline]
    pub fn chip_active_fg(&self) -> Hsla {
        if self.dark {
            mix_hsla(self.info, self.fg, 0.36)
        } else {
            self.info
        }
    }

    /// Resolve the active theme's chromatic accent color.
    ///
    /// Built-in neutral themes keep `primary` achromatic (near-black in light
    /// mode, near-white in dark mode) and carry their accent hue on `info`
    /// (`chart-category-1`), whereas custom and plugin themes may assign a
    /// chromatic `primary`.
    #[inline]
    pub fn theme_accent(&self) -> Hsla {
        let p: Rgba = self.primary.into();
        let chroma = p.r.max(p.g).max(p.b) - p.r.min(p.g).min(p.b);
        if chroma >= 0.12 {
            self.primary
        } else {
            self.info
        }
    }

    /// Tinted theme-accent fill for enabled toggle capsules and multi-select chips.
    #[inline]
    pub fn capsule_active_bg(&self) -> Hsla {
        mix_hsla(
            self.card_surface,
            self.theme_accent(),
            if self.dark { 0.22 } else { 0.14 },
        )
    }

    /// Hover fill for enabled toggle capsules and multi-select chips.
    #[inline]
    pub fn capsule_active_hover_bg(&self) -> Hsla {
        mix_hsla(
            self.card_surface,
            self.theme_accent(),
            if self.dark { 0.30 } else { 0.21 },
        )
    }

    /// Accent hairline border framing enabled toggle capsules and multi-select chips.
    #[inline]
    pub fn capsule_active_border(&self) -> Hsla {
        with_alpha(self.theme_accent(), if self.dark { 0.54 } else { 0.48 })
    }

    /// High-contrast chromatic ink paired with [`Self::capsule_active_bg`].
    #[inline]
    pub fn capsule_active_fg(&self) -> Hsla {
        if self.dark {
            mix_hsla(self.theme_accent(), self.fg, 0.32)
        } else {
            mix_hsla(self.theme_accent(), self.fg, 0.28)
        }
    }

    /// Quiet neutral fill for disabled toggle capsules sitting inside a card.
    #[inline]
    pub fn capsule_inactive_bg(&self) -> Hsla {
        mix_hsla(
            self.card_surface,
            self.fg,
            if self.dark { 0.03 } else { 0.025 },
        )
    }

    /// Hover fill for disabled toggle capsules sitting inside a card.
    #[inline]
    pub fn capsule_inactive_hover_bg(&self) -> Hsla {
        mix_hsla(
            self.card_surface,
            self.fg,
            if self.dark { 0.08 } else { 0.06 },
        )
    }

    /// High-contrast inverted pill fill for selected filter chips.
    #[inline]
    pub fn inverted_chip_bg(&self) -> Hsla {
        self.fg
    }

    /// High-contrast ink paired with [`Self::inverted_chip_bg`].
    #[inline]
    pub fn inverted_chip_fg(&self) -> Hsla {
        contrast_fg(self.fg)
    }
}

/// Apply the user's configured UI font family onto a root NSH `View` if set.
pub fn apply_ui_font(mut el: View, appearance: &NshUiAppearance) -> View {
    if let Some(family) = appearance.ui_font_shared() {
        el = el.font_family(family);
    }
    el
}
