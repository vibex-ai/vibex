//! Shared borderless tonal color-block theme, locale, and appearance contracts
//! for the Vibex desktop topbar NSH surfaces (Global Search, Remote Instances,
//! and Mobile Device Pairing).

use nsh_core::prelude::*;
pub use vibex_nsh_ui::{ThemeRgba, apply_ui_font, contrast_fg, mix_hsla, to_hsla, with_alpha};

/// Locale mirrored from the host desktop application across all 10 shipped languages.
pub type TopbarLocale = vibex_nsh_ui::NshLocale;

/// Active typography and motion appearance pushed from the desktop host.
pub type TopbarAppearance = vibex_nsh_ui::NshUiAppearance;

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

impl From<vibex_nsh_ui::NshThemePalette> for TopbarThemePalette {
    fn from(p: vibex_nsh_ui::NshThemePalette) -> Self {
        Self {
            dark: p.dark,
            canvas_bg: p.canvas_bg,
            surface_card: p.surface_card,
            surface_tile: p.surface_tile,
            surface_elevated: p.surface_elevated,
            surface_subtle: p.surface_subtle,
            surface_hover: p.surface_hover,
            surface_active: p.surface_active,
            pill_track: p.pill_track,
            input_bg: p.input_bg,
            fg: p.fg,
            fg_secondary: p.fg_secondary,
            fg_muted: p.fg_muted,
            primary: p.primary,
            primary_fg: p.primary_fg,
            info: p.info,
            success: p.success,
            warning: p.warning,
            danger: p.danger,
        }
    }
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

    /// Whether the floating topbar shell renders on a translucent frosted-glass
    /// surface (`surface_elevated` alpha below full opacity).
    #[inline]
    pub fn is_frosted_shell(&self) -> bool {
        self.surface_elevated.a < 0.99
    }

    /// Shell background for floating topbar overlays / popovers / modals.
    #[inline]
    pub fn shell_bg(&self) -> Hsla {
        self.surface_elevated
    }

    /// Grouped section card sitting inside `shell_bg`.
    #[inline]
    pub fn card_bg(&self) -> Hsla {
        if self.is_frosted_shell() {
            return with_alpha(self.fg, if self.dark { 0.055 } else { 0.04 });
        }
        if self.dark {
            mix_hsla(self.surface_elevated, self.fg, 0.045)
        } else {
            self.surface_card
        }
    }

    /// Raised inner tile sitting inside a `card_bg` block.
    #[inline]
    pub fn tile_bg(&self) -> Hsla {
        if self.is_frosted_shell() {
            return if self.dark {
                with_alpha(self.fg, 0.14)
            } else {
                with_alpha(self.surface_tile, 0.78)
            };
        }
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
        if self.is_frosted_shell() {
            return if self.dark {
                with_alpha(rgb(0x000000).into(), if on_card { 0.28 } else { 0.24 })
            } else {
                with_alpha(self.fg, if on_card { 0.08 } else { 0.065 })
            };
        }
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
        if self.is_frosted_shell() {
            return if self.dark {
                with_alpha(rgb(0x000000).into(), if on_card { 0.26 } else { 0.22 })
            } else {
                with_alpha(self.fg, if on_card { 0.075 } else { 0.055 })
            };
        }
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
        if self.is_frosted_shell() {
            return with_alpha(accent, if self.dark { 0.16 } else { 0.11 });
        }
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
        if self.is_frosted_shell() {
            return with_alpha(self.fg, if self.dark { 0.10 } else { 0.07 });
        }
        if self.dark {
            mix_hsla(self.shell_bg(), self.fg, 0.09)
        } else {
            mix_hsla(self.shell_bg(), self.fg, 0.065)
        }
    }

    /// Tonal footer band sitting cleanly at the bottom of a floating surface.
    #[inline]
    pub fn footer_bg(&self) -> Hsla {
        if self.is_frosted_shell() {
            return if self.dark {
                with_alpha(rgb(0x000000).into(), 0.16)
            } else {
                with_alpha(self.fg, 0.035)
            };
        }
        if self.dark {
            mix_hsla(self.shell_bg(), self.canvas_bg, 0.35)
        } else {
            mix_hsla(self.shell_bg(), self.fg, 0.03)
        }
    }

    /// Active row highlight wash inside lists (Global Search, Runtime Manager).
    #[inline]
    pub fn selected_row_bg(&self) -> Hsla {
        if self.is_frosted_shell() {
            return with_alpha(self.primary, if self.dark { 0.18 } else { 0.11 });
        }
        mix_hsla(
            self.shell_bg(),
            self.primary,
            if self.dark { 0.18 } else { 0.10 },
        )
    }

    /// Hover row highlight wash inside lists.
    #[inline]
    pub fn hover_row_bg(&self) -> Hsla {
        if self.is_frosted_shell() {
            return with_alpha(self.fg, if self.dark { 0.075 } else { 0.05 });
        }
        if self.dark {
            mix_hsla(self.shell_bg(), self.fg, 0.065)
        } else {
            mix_hsla(self.shell_bg(), self.fg, 0.045)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frosted_topbar_shell_uses_translucent_inner_chrome() {
        for dark in [true, false] {
            let solid = TopbarTheme::for_mode(dark);
            assert!(!solid.is_frosted_shell());

            // Mirror 8-bit `ThemeRgba` quantization at the high-coverage
            // desktop frosted popover opacities (0.97 dark / 0.98 light).
            let alpha_u8: u8 = if dark { 0xF7 } else { 0xFA };
            let mut frosted = solid;
            frosted.surface_elevated =
                with_alpha(solid.surface_elevated, f32::from(alpha_u8) / 255.0);
            assert!(frosted.is_frosted_shell());
            assert!(frosted.card_bg().a < 0.25);
            assert!(frosted.tile_bg().a < 0.85);
            assert!(frosted.segmented_track(false).a < 0.35);
            assert!(frosted.recessed_input_bg(false).a < 0.35);
            assert!(frosted.footer_bg().a < 0.25);
            assert!(frosted.hover_row_bg().a < 0.20);
            assert!(frosted.selected_row_bg().a < 0.30);
            assert!(frosted.keycap_bg().a < 0.20);
        }
    }
}
