//! Semantic color tokens and restrained surface hierarchy for the NSH Usage
//! Statistics dashboard.

use nsh_core::prelude::*;
use vibex_core::{AgentQuotaStatus, AgentSubscriptionQuota};

use crate::bridge::{ThemeRgba, UsageSnapshot, UsageThemePalette};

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

#[inline]
fn to_hsla(c: ThemeRgba) -> Hsla {
    rgba(c.0).into()
}

#[derive(Clone, Copy, PartialEq)]
pub struct UsageTheme {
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
    pub border: Hsla,
    pub border_subtle: Hsla,
    pub border_strong: Hsla,
    pub fg: Hsla,
    pub fg_secondary: Hsla,
    pub fg_muted: Hsla,
    pub primary: Hsla,
    pub primary_fg: Hsla,
    pub info: Hsla,
    pub success: Hsla,
    pub warning: Hsla,
    pub danger: Hsla,
    pub chart_grid: Hsla,
    pub chart_series: [Hsla; 5],
    pub chart_categories: [Hsla; 10],
}

impl UsageTheme {
    pub fn from_snapshot(snap: &UsageSnapshot) -> Self {
        snap.theme_palette
            .map(Self::from_palette)
            .unwrap_or_else(|| Self::for_mode(snap.dark_mode))
    }

    pub fn from_palette(p: UsageThemePalette) -> Self {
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
            border: to_hsla(p.border),
            border_subtle: to_hsla(p.border_subtle),
            border_strong: to_hsla(p.border_strong),
            fg: to_hsla(p.fg),
            fg_secondary: to_hsla(p.fg_secondary),
            fg_muted: to_hsla(p.fg_muted),
            primary: to_hsla(p.primary),
            primary_fg: to_hsla(p.primary_fg),
            info: to_hsla(p.info),
            success: to_hsla(p.success),
            warning: to_hsla(p.warning),
            danger: to_hsla(p.danger),
            chart_grid: to_hsla(p.chart_grid),
            chart_series: p.chart_series.map(to_hsla),
            chart_categories: p.chart_categories.map(to_hsla),
        }
    }

    pub fn for_mode(dark: bool) -> Self {
        if dark {
            Self {
                dark: true,
                canvas_bg: rgb(0x0B0C0F).into(),
                surface_card: rgb(0x13151B).into(),
                surface_tile: rgb(0x181B23).into(),
                surface_elevated: rgb(0x1E222B).into(),
                surface_subtle: rgba(0xFFFFFF0C).into(),
                surface_hover: rgba(0xFFFFFF12).into(),
                surface_active: rgba(0xFFFFFF1C).into(),
                pill_track: rgba(0xFFFFFF0F).into(),
                input_bg: rgb(0x171A21).into(),
                border: rgba(0xFFFFFF18).into(),
                border_subtle: rgba(0xFFFFFF0E).into(),
                border_strong: rgba(0xFFFFFF2A).into(),
                fg: rgb(0xF4F5F7).into(),
                fg_secondary: rgb(0xC5CAD3).into(),
                fg_muted: rgb(0x88909E).into(),
                primary: rgb(0x60A5FA).into(),
                primary_fg: rgb(0x09090B).into(),
                info: rgb(0x60A5FA).into(),
                success: rgb(0x34D399).into(),
                warning: rgb(0xFBBF24).into(),
                danger: rgb(0xF87171).into(),
                chart_grid: rgba(0xFFFFFF16).into(),
                chart_series: [
                    rgb(0x60A5FA).into(),
                    rgb(0xA78BFA).into(),
                    rgb(0x38BDF8).into(),
                    rgb(0x34D399).into(),
                    rgb(0xF59E0B).into(),
                ],
                chart_categories: [
                    rgb(0x60A5FA).into(),
                    rgb(0x34D399).into(),
                    rgb(0xA78BFA).into(),
                    rgb(0xF59E0B).into(),
                    rgb(0xF472B6).into(),
                    rgb(0x2DD4BF).into(),
                    rgb(0xFB7185).into(),
                    rgb(0x818CF8).into(),
                    rgb(0xA3E635).into(),
                    rgb(0x94A3B8).into(),
                ],
            }
        } else {
            Self {
                dark: false,
                canvas_bg: rgb(0xFFFFFF).into(),
                surface_card: rgb(0xF8F9FB).into(),
                surface_tile: rgb(0xFFFFFF).into(),
                surface_elevated: rgb(0xFFFFFF).into(),
                surface_subtle: rgb(0xF2F4F7).into(),
                surface_hover: rgba(0x0F172A0E).into(),
                surface_active: rgba(0x0F172A16).into(),
                pill_track: rgba(0x0F172A0C).into(),
                input_bg: rgb(0xFFFFFF).into(),
                border: rgba(0x0F172A18).into(),
                border_subtle: rgba(0x0F172A0F).into(),
                border_strong: rgba(0x0F172A28).into(),
                fg: rgb(0x111318).into(),
                fg_secondary: rgb(0x3F4552).into(),
                fg_muted: rgb(0x6E7685).into(),
                primary: rgb(0x2563EB).into(),
                primary_fg: rgb(0xFFFFFF).into(),
                info: rgb(0x2563EB).into(),
                success: rgb(0x059669).into(),
                warning: rgb(0xD97706).into(),
                danger: rgb(0xDC2626).into(),
                chart_grid: rgba(0x0F172A14).into(),
                chart_series: [
                    rgb(0x2563EB).into(),
                    rgb(0x7C3AED).into(),
                    rgb(0x0284C7).into(),
                    rgb(0x059669).into(),
                    rgb(0xD97706).into(),
                ],
                chart_categories: [
                    rgb(0x2563EB).into(),
                    rgb(0x059669).into(),
                    rgb(0x7C3AED).into(),
                    rgb(0xD97706).into(),
                    rgb(0xDB2777).into(),
                    rgb(0x0D9488).into(),
                    rgb(0xE11D48).into(),
                    rgb(0x4F46E5).into(),
                    rgb(0x65A30D).into(),
                    rgb(0x64748B).into(),
                ],
            }
        }
    }

    #[inline]
    pub fn chart_1(&self) -> Hsla {
        self.chart_series[0]
    }
    #[inline]
    pub fn chart_2(&self) -> Hsla {
        self.chart_series[1]
    }
    #[inline]
    pub fn chart_3(&self) -> Hsla {
        self.chart_series[2]
    }
    #[inline]
    pub fn chart_4(&self) -> Hsla {
        self.chart_series[3]
    }
    #[inline]
    pub fn chart_5(&self) -> Hsla {
        self.chart_series[4]
    }

    #[inline]
    pub fn category_color(&self, index: usize) -> Hsla {
        self.chart_categories[index.min(self.chart_categories.len() - 1)]
    }

    pub fn heatmap_color(&self, level: Option<u8>) -> Hsla {
        match level {
            None => self.surface_tile,
            Some(0) => with_alpha(self.fg_muted, if self.dark { 0.16 } else { 0.15 }),
            Some(1) => with_alpha(self.primary, 0.24),
            Some(2) => with_alpha(self.primary, 0.46),
            Some(3) => with_alpha(self.primary, 0.70),
            Some(_) => with_alpha(self.primary, 0.95),
        }
    }

    /// Recessed track fill for segmented controls, adapting to whether the track
    /// sits directly on `canvas_bg` or nested inside a `surface_card` plate.
    #[inline]
    pub fn segmented_track(&self, on_card: bool) -> Hsla {
        if on_card {
            if self.dark {
                mix_hsla(self.surface_card, self.canvas_bg, 0.55)
            } else {
                mix_hsla(self.surface_card, self.fg, 0.055)
            }
        } else {
            self.surface_card
        }
    }

    /// Accent-tinted opaque KPI plate sitting directly on `canvas_bg`.
    #[inline]
    pub fn primary_kpi_surface(&self, accent: Hsla) -> Hsla {
        mix_hsla(
            self.surface_card,
            accent,
            if self.dark { 0.13 } else { 0.08 },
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

    pub fn quota_remaining_color(&self, remaining_pct: Option<f64>, unlimited: bool) -> Hsla {
        if unlimited {
            return self.success;
        }
        match remaining_pct {
            Some(p) if p <= 15.0 => self.danger,
            Some(p) if p <= 35.0 => self.warning,
            Some(_) => self.success,
            None => self.fg_muted,
        }
    }

    pub fn quota_status_color(&self, quota: &AgentSubscriptionQuota) -> Hsla {
        match quota.status {
            AgentQuotaStatus::Available => {
                if let Some(lowest) = quota.lowest_remaining_percent() {
                    self.quota_remaining_color(Some(lowest), false)
                } else {
                    self.success
                }
            }
            AgentQuotaStatus::LocalOnly => self.primary,
            AgentQuotaStatus::ApiKeyOnly => self.chart_3(),
            AgentQuotaStatus::Error => self.danger,
            AgentQuotaStatus::Unauthenticated | AgentQuotaStatus::Unavailable => self.fg_muted,
        }
    }
}
