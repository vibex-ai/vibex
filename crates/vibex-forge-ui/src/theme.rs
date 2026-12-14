//! Semantic color tokens and restrained surface hierarchy for the NSH Repo Hub.
//!
//! Aligns with Vibex's native desktop palette (`module_surface` borderless
//! plates, subtle hairlines, disciplined semantic status tones).

use nsh_core::prelude::*;
use vibex_ui::ForgeStatusTone;

use crate::bridge::{ForgeHubSnapshot, ForgeHubThemePalette, ThemeRgba};

#[inline]
pub fn with_alpha(color: Hsla, alpha: f32) -> Hsla {
    Hsla {
        a: alpha.clamp(0.0, 1.0),
        ..color
    }
}

#[inline]
pub fn contrast_fg(bg: Hsla) -> Hsla {
    if bg.l > 0.64 {
        rgb(0x111318).into()
    } else {
        rgb(0xFFFFFF).into()
    }
}

#[inline]
fn to_hsla(c: ThemeRgba) -> Hsla {
    rgba(c.0).into()
}

#[derive(Clone, Copy, PartialEq)]
pub struct ForgeTheme {
    pub dark: bool,
    pub sidebar_bg: Hsla,
    pub canvas_bg: Hsla,
    pub surface_card: Hsla,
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
    pub primary_hover: Hsla,
    pub primary_fg: Hsla,
    pub info: Hsla,
    pub success: Hsla,
    pub warning: Hsla,
    pub danger: Hsla,
    pub danger_fg: Hsla,
    pub merged: Hsla,
    pub scrim: Hsla,
}

impl ForgeTheme {
    pub fn from_snapshot(snap: &ForgeHubSnapshot) -> Self {
        snap.theme_palette
            .map(Self::from_palette)
            .unwrap_or_else(|| Self::for_mode(snap.dark_mode))
    }

    pub fn from_palette(p: ForgeHubThemePalette) -> Self {
        Self {
            dark: p.dark,
            sidebar_bg: to_hsla(p.sidebar_bg),
            canvas_bg: to_hsla(p.canvas_bg),
            surface_card: to_hsla(p.surface_card),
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
            primary_hover: to_hsla(p.primary_hover),
            primary_fg: to_hsla(p.primary_fg),
            info: to_hsla(p.info),
            success: to_hsla(p.success),
            warning: to_hsla(p.warning),
            danger: to_hsla(p.danger),
            danger_fg: to_hsla(p.danger_fg),
            merged: to_hsla(p.merged),
            scrim: to_hsla(p.scrim),
        }
    }

    pub fn for_mode(dark: bool) -> Self {
        if dark {
            Self {
                dark: true,
                sidebar_bg: rgb(0x111216).into(),
                canvas_bg: rgb(0x0B0C0F).into(),
                surface_card: rgb(0x16181E).into(),
                surface_elevated: rgb(0x1D2028).into(),
                surface_subtle: rgba(0xFFFFFF0B).into(),
                surface_hover: rgba(0xFFFFFF12).into(),
                surface_active: rgba(0xFFFFFF1C).into(),
                pill_track: rgba(0xFFFFFF0E).into(),
                input_bg: rgb(0x171920).into(),
                border: rgba(0xFFFFFF18).into(),
                border_subtle: rgba(0xFFFFFF0E).into(),
                border_strong: rgba(0xFFFFFF28).into(),
                fg: rgb(0xF4F5F7).into(),
                fg_secondary: rgb(0xC5CAD3).into(),
                fg_muted: rgb(0x88909E).into(),
                primary: rgb(0xE4E4E7).into(),
                primary_hover: rgb(0xD4D4D8).into(),
                primary_fg: rgb(0x09090B).into(),
                info: rgb(0x60A5FA).into(),
                success: rgb(0x34D399).into(),
                warning: rgb(0xFBBF24).into(),
                danger: rgb(0xF87171).into(),
                danger_fg: rgb(0xFFFFFF).into(),
                merged: rgb(0xA78BFA).into(),
                scrim: rgba(0x000000A8).into(),
            }
        } else {
            Self {
                dark: false,
                sidebar_bg: rgb(0xF6F7F9).into(),
                canvas_bg: rgb(0xFFFFFF).into(),
                surface_card: rgb(0xFFFFFF).into(),
                surface_elevated: rgb(0xFFFFFF).into(),
                surface_subtle: rgb(0xF4F5F7).into(),
                surface_hover: rgba(0x0F172A0E).into(),
                surface_active: rgba(0x0F172A16).into(),
                pill_track: rgba(0x0F172A0C).into(),
                input_bg: rgb(0xFFFFFF).into(),
                border: rgba(0x0F172A18).into(),
                border_subtle: rgba(0x0F172A0E).into(),
                border_strong: rgba(0x0F172A26).into(),
                fg: rgb(0x111318).into(),
                fg_secondary: rgb(0x3F4552).into(),
                fg_muted: rgb(0x6E7685).into(),
                primary: rgb(0x1F2024).into(),
                primary_hover: rgb(0x2E3038).into(),
                primary_fg: rgb(0xFAFAFA).into(),
                info: rgb(0x2563EB).into(),
                success: rgb(0x059669).into(),
                warning: rgb(0xD97706).into(),
                danger: rgb(0xDC2626).into(),
                danger_fg: rgb(0xFFFFFF).into(),
                merged: rgb(0x7C3AED).into(),
                scrim: rgba(0x0F172A66).into(),
            }
        }
    }

    pub fn tone_color(&self, tone: ForgeStatusTone) -> Hsla {
        match tone {
            ForgeStatusTone::Neutral => self.fg_muted,
            ForgeStatusTone::Info => self.info,
            ForgeStatusTone::Success => self.success,
            ForgeStatusTone::Warning => self.warning,
            ForgeStatusTone::Danger => self.danger,
            ForgeStatusTone::Merged => self.merged,
        }
    }
}
