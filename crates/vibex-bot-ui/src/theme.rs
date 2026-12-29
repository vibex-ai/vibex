//! Curated Apple-grade Light & Dark design tokens and luminous per-Bot
//! gradient palettes for the NSH Bot Space.

use nsh_core::prelude::*;
use vibex_core::{BotAutonomyPreset, BotAvatarColor, BotReplyStyle};

use crate::bridge::{BotSpaceLocale, BotSpaceSnapshot, BotSpaceThemePalette, ThemeRgba};

/// Adjust the opacity channel of an `Hsla` color.
#[inline]
pub fn with_alpha(color: Hsla, alpha: f32) -> Hsla {
    Hsla {
        a: alpha.clamp(0.0, 1.0),
        ..color
    }
}

/// Multiply the existing opacity channel of an `Hsla` color by `factor`,
/// matching GPUI's `Hsla::opacity(factor)` semantics for translucent tokens
/// such as `theme.border`.
#[inline]
pub fn scale_alpha(color: Hsla, factor: f32) -> Hsla {
    Hsla {
        a: (color.a * factor).clamp(0.0, 1.0),
        ..color
    }
}

/// Pick a crisp light or dark foreground ink for an arbitrary fill color.
#[inline]
pub fn contrast_fg(bg: Hsla) -> Hsla {
    if bg.l > 0.64 {
        rgb(0x111318).into()
    } else {
        rgb(0xFFFFFF).into()
    }
}

/// Linearly interpolate between two `Hsla` colors in sRGB space, matching the
/// desktop workbench's `motion::mix` helper.
#[inline]
pub fn mix_hsla(a: Hsla, b: Hsla, t: f32) -> Hsla {
    let t = t.clamp(0.0, 1.0);
    let inv = 1.0 - t;
    let ra: Rgba = a.into();
    let rb: Rgba = b.into();
    Rgba {
        r: ra.r * inv + rb.r * t,
        g: ra.g * inv + rb.g * t,
        b: ra.b * inv + rb.b * t,
        a: ra.a * inv + rb.a * t,
    }
    .into()
}

#[inline]
fn to_hsla(c: ThemeRgba) -> Hsla {
    rgba(c.0).into()
}

/// Complete semantic surface palette for the embedded NSH Bot Space.
#[derive(Clone, Copy, PartialEq)]
pub struct SpaceTheme {
    pub dark: bool,
    pub sidebar_bg: Hsla,
    pub canvas_bg: Hsla,
    pub inspector_bg: Hsla,
    pub glass_header_bg: Hsla,
    pub surface_card: Hsla,
    pub surface_elevated: Hsla,
    pub surface_subtle: Hsla,
    pub surface_hover: Hsla,
    pub surface_active: Hsla,
    pub pill_track: Hsla,
    pub input_bg: Hsla,
    pub composer_border: Hsla,
    pub composer_focus_border: Hsla,
    pub border: Hsla,
    pub border_subtle: Hsla,
    pub border_strong: Hsla,
    pub fg: Hsla,
    pub fg_secondary: Hsla,
    pub fg_muted: Hsla,
    pub primary: Hsla,
    pub primary_hover: Hsla,
    pub primary_fg: Hsla,
    pub success: Hsla,
    pub warning: Hsla,
    pub danger: Hsla,
    pub danger_fg: Hsla,
    pub info: Hsla,
    pub inline_code_fg: Hsla,
    pub inline_code_bg: Hsla,
    pub chart_1: Hsla,
    pub chart_2: Hsla,
    pub chart_3: Hsla,
    pub chart_4: Hsla,
    pub chart_5: Hsla,
    pub bot_bubble_bg: Hsla,
    pub bot_bubble_border: Hsla,
    pub user_bubble_bg: Hsla,
    pub user_bubble_fg: Hsla,
    pub scrim: Hsla,
}

impl SpaceTheme {
    /// Whether the Bot sidebar is hosted over a transparent or frosted desktop
    /// sidebar surface (`sidebar_bg` alpha near zero).
    #[inline]
    pub fn is_frosted_sidebar(&self) -> bool {
        self.sidebar_bg.a < 0.01
    }

    /// Selected/active Bot or Room card fill inside the left sidebar.
    ///
    /// Uses translucent frosted glass over a transparent/frosted desktop
    /// sidebar while preserving the opaque card fill in standard mode.
    #[inline]
    pub fn sidebar_selected_card(&self) -> Hsla {
        if self.is_frosted_sidebar() {
            if self.dark {
                with_alpha(self.fg, 0.11)
            } else {
                with_alpha(self.surface_card, 0.68)
            }
        } else {
            self.surface_card
        }
    }

    /// Subtle glass surface for sidebar controls (search pill, tags, filter
    /// chips, peer cards, and inline banners) when the sidebar is frosted.
    #[inline]
    pub fn sidebar_subtle_surface(&self) -> Hsla {
        if self.is_frosted_sidebar() {
            with_alpha(self.fg, if self.dark { 0.075 } else { 0.055 })
        } else {
            self.surface_subtle
        }
    }

    /// Active/selected icon button or topic pill fill inside the left sidebar.
    #[inline]
    pub fn sidebar_control_active(&self) -> Hsla {
        if self.is_frosted_sidebar() {
            if self.dark {
                with_alpha(self.fg, 0.14)
            } else {
                with_alpha(self.surface_card, 0.72)
            }
        } else {
            self.surface_active
        }
    }

    /// Hover wash for sidebar rows and buttons.
    #[inline]
    pub fn sidebar_hover_surface(&self) -> Hsla {
        if self.is_frosted_sidebar() {
            with_alpha(self.fg, if self.dark { 0.08 } else { 0.065 })
        } else {
            self.surface_hover
        }
    }

    /// Subtle specular hairline border for elevated cards/pills on a frosted
    /// sidebar.
    #[inline]
    pub fn sidebar_glass_border(&self) -> Hsla {
        if self.is_frosted_sidebar() {
            with_alpha(self.fg, if self.dark { 0.13 } else { 0.10 })
        } else {
            self.border_subtle
        }
    }

    /// Resolve `SpaceTheme` from the desktop snapshot's active Vibex theme
    /// palette, falling back to `for_mode(snap.dark_mode)` when unset.
    pub fn from_snapshot(snap: &BotSpaceSnapshot) -> Self {
        snap.theme_palette
            .map(Self::from_palette)
            .unwrap_or_else(|| Self::for_mode(snap.dark_mode))
    }

    pub fn from_palette(p: BotSpaceThemePalette) -> Self {
        Self {
            dark: p.dark,
            sidebar_bg: to_hsla(p.sidebar_bg),
            canvas_bg: to_hsla(p.canvas_bg),
            inspector_bg: to_hsla(p.inspector_bg),
            glass_header_bg: to_hsla(p.glass_header_bg),
            surface_card: to_hsla(p.surface_card),
            surface_elevated: to_hsla(p.surface_elevated),
            surface_subtle: to_hsla(p.surface_subtle),
            surface_hover: to_hsla(p.surface_hover),
            surface_active: to_hsla(p.surface_active),
            pill_track: to_hsla(p.pill_track),
            input_bg: to_hsla(p.input_bg),
            composer_border: to_hsla(p.composer_border),
            composer_focus_border: to_hsla(p.composer_focus_border),
            border: to_hsla(p.border),
            border_subtle: to_hsla(p.border_subtle),
            border_strong: to_hsla(p.border_strong),
            fg: to_hsla(p.fg),
            fg_secondary: to_hsla(p.fg_secondary),
            fg_muted: to_hsla(p.fg_muted),
            primary: to_hsla(p.primary),
            primary_hover: to_hsla(p.primary_hover),
            primary_fg: to_hsla(p.primary_fg),
            success: to_hsla(p.success),
            warning: to_hsla(p.warning),
            danger: to_hsla(p.danger),
            danger_fg: to_hsla(p.danger_fg),
            info: to_hsla(p.info),
            inline_code_fg: to_hsla(p.inline_code_fg),
            inline_code_bg: to_hsla(p.inline_code_bg),
            chart_1: to_hsla(p.chart_1),
            chart_2: to_hsla(p.chart_2),
            chart_3: to_hsla(p.chart_3),
            chart_4: to_hsla(p.chart_4),
            chart_5: to_hsla(p.chart_5),
            bot_bubble_bg: to_hsla(p.bot_bubble_bg),
            bot_bubble_border: to_hsla(p.bot_bubble_border),
            user_bubble_bg: to_hsla(p.user_bubble_bg),
            user_bubble_fg: to_hsla(p.user_bubble_fg),
            scrim: to_hsla(p.scrim),
        }
    }

    pub fn for_mode(dark: bool) -> Self {
        if dark {
            Self {
                dark: true,
                sidebar_bg: rgb(0x111216).into(),
                canvas_bg: rgb(0x0B0C0F).into(),
                inspector_bg: rgb(0x111216).into(),
                glass_header_bg: rgba(0x0B0C0FD8).into(),
                surface_card: rgb(0x17191F).into(),
                surface_elevated: rgb(0x1D2028).into(),
                surface_subtle: rgba(0xFFFFFF0D).into(),
                surface_hover: rgba(0xFFFFFF14).into(),
                surface_active: rgba(0xFFFFFF1E).into(),
                pill_track: rgba(0xFFFFFF10).into(),
                input_bg: rgb(0x1E2026).into(),
                composer_border: rgba(0xF5F6F824).into(),
                composer_focus_border: rgba(0xA1A1AA99).into(),
                border: rgba(0xFFFFFF16).into(),
                border_subtle: rgba(0xFFFFFF0D).into(),
                border_strong: rgba(0xFFFFFF24).into(),
                fg: rgb(0xF5F6F8).into(),
                fg_secondary: rgb(0xC6CBD4).into(),
                fg_muted: rgb(0x88909E).into(),
                primary: rgb(0xE4E4E7).into(),
                primary_hover: rgb(0xD4D4D8).into(),
                primary_fg: rgb(0x09090B).into(),
                success: rgb(0x34D399).into(),
                warning: rgb(0xFBBF24).into(),
                danger: rgb(0xF87171).into(),
                danger_fg: rgb(0xFFFFFF).into(),
                info: rgb(0x4CA5FF).into(),
                inline_code_fg: rgb(0x6587F0).into(),
                inline_code_bg: rgba(0x3B82F626).into(),
                chart_1: rgb(0x60A5FA).into(),
                chart_2: rgb(0x34D399).into(),
                chart_3: rgb(0xFBBF24).into(),
                chart_4: rgb(0xC084FC).into(),
                chart_5: rgb(0xF87171).into(),
                bot_bubble_bg: rgb(0x1E2028).into(),
                bot_bubble_border: rgba(0xFFFFFF14).into(),
                user_bubble_bg: rgb(0x112C81).into(),
                user_bubble_fg: rgb(0xF5F6F8).into(),
                scrim: rgba(0x000000A8).into(),
            }
        } else {
            Self {
                dark: false,
                sidebar_bg: rgb(0xF5F6F8).into(),
                canvas_bg: rgb(0xFFFFFF).into(),
                inspector_bg: rgb(0xF9FAFB).into(),
                glass_header_bg: rgba(0xFFFFFFDC).into(),
                surface_card: rgb(0xFFFFFF).into(),
                surface_elevated: rgb(0xFFFFFF).into(),
                surface_subtle: rgba(0x0F172A0A).into(),
                surface_hover: rgba(0x0F172A12).into(),
                surface_active: rgba(0x0F172A19).into(),
                pill_track: rgba(0x0F172A0D).into(),
                input_bg: rgb(0xFFFFFF).into(),
                composer_border: rgba(0x0F172A17).into(),
                composer_focus_border: rgba(0x3F3F4699).into(),
                border: rgba(0x0F172A17).into(),
                border_subtle: rgba(0x0F172A0D).into(),
                border_strong: rgba(0x0F172A26).into(),
                fg: rgb(0x111318).into(),
                fg_secondary: rgb(0x3F4552).into(),
                fg_muted: rgb(0x6E7685).into(),
                primary: rgb(0x232328).into(),
                primary_hover: rgb(0x303036).into(),
                primary_fg: rgb(0xFAFAFA).into(),
                success: rgb(0x10B981).into(),
                warning: rgb(0xD97706).into(),
                danger: rgb(0xDC2626).into(),
                danger_fg: rgb(0xFFFFFF).into(),
                info: rgb(0x0083FD).into(),
                inline_code_fg: rgb(0x883B0D).into(),
                inline_code_bg: rgba(0xF973161A).into(),
                chart_1: rgb(0x2563EB).into(),
                chart_2: rgb(0x10B981).into(),
                chart_3: rgb(0xD97706).into(),
                chart_4: rgb(0x7C3AED).into(),
                chart_5: rgb(0xDC2626).into(),
                bot_bubble_bg: rgb(0xF3F4F7).into(),
                bot_bubble_border: rgba(0x0F172A0F).into(),
                user_bubble_bg: rgb(0x232328).into(),
                user_bubble_fg: rgb(0xFFFFFF).into(),
                scrim: rgba(0x0F172A66).into(),
            }
        }
    }
}

/// Signature luminous color system for each `BotAvatarColor`.
#[derive(Clone, Copy)]
pub struct BotPalette {
    pub accent: Hsla,
    pub grad_from: Hsla,
    pub grad_to: Hsla,
    pub bubble_from: Hsla,
    pub bubble_to: Hsla,
    pub bubble_fg: Hsla,
    pub soft_tint: Hsla,
    pub ring_glow: Hsla,
    pub hex_from: &'static str,
    pub hex_to: &'static str,
    pub hex_highlight: &'static str,
}

pub fn bot_palette(color: BotAvatarColor, dark: bool) -> BotPalette {
    match color {
        BotAvatarColor::Sky => BotPalette {
            accent: rgb(0x0EA5E9).into(),
            grad_from: rgb(0x38BDF8).into(),
            grad_to: rgb(0x0284C7).into(),
            bubble_from: rgb(0x0EA5E9).into(),
            bubble_to: rgb(0x2563EB).into(),
            bubble_fg: rgb(0xFFFFFF).into(),
            soft_tint: if dark {
                rgba(0x0EA5E924).into()
            } else {
                rgba(0x0EA5E918).into()
            },
            ring_glow: rgba(0x38BDF866).into(),
            hex_from: "#38BDF8",
            hex_to: "#0284C7",
            hex_highlight: "#BAE6FD",
        },
        BotAvatarColor::Indigo => BotPalette {
            accent: rgb(0x6366F1).into(),
            grad_from: rgb(0x818CF8).into(),
            grad_to: rgb(0x4F46E5).into(),
            bubble_from: rgb(0x6366F1).into(),
            bubble_to: rgb(0x4338CA).into(),
            bubble_fg: rgb(0xFFFFFF).into(),
            soft_tint: if dark {
                rgba(0x6366F128).into()
            } else {
                rgba(0x6366F118).into()
            },
            ring_glow: rgba(0x818CF866).into(),
            hex_from: "#818CF8",
            hex_to: "#4F46E5",
            hex_highlight: "#C7D2FE",
        },
        BotAvatarColor::Teal => BotPalette {
            accent: rgb(0x14B8A6).into(),
            grad_from: rgb(0x2DD4BF).into(),
            grad_to: rgb(0x0D9488).into(),
            bubble_from: rgb(0x14B8A6).into(),
            bubble_to: rgb(0x0F766E).into(),
            bubble_fg: rgb(0xFFFFFF).into(),
            soft_tint: if dark {
                rgba(0x14B8A624).into()
            } else {
                rgba(0x14B8A618).into()
            },
            ring_glow: rgba(0x2DD4BF66).into(),
            hex_from: "#2DD4BF",
            hex_to: "#0D9488",
            hex_highlight: "#99F6E4",
        },
        BotAvatarColor::Emerald => BotPalette {
            accent: rgb(0x10B981).into(),
            grad_from: rgb(0x34D399).into(),
            grad_to: rgb(0x059669).into(),
            bubble_from: rgb(0x10B981).into(),
            bubble_to: rgb(0x047857).into(),
            bubble_fg: rgb(0xFFFFFF).into(),
            soft_tint: if dark {
                rgba(0x10B98124).into()
            } else {
                rgba(0x10B98118).into()
            },
            ring_glow: rgba(0x34D39966).into(),
            hex_from: "#34D399",
            hex_to: "#059669",
            hex_highlight: "#A7F3D0",
        },
        BotAvatarColor::Amber => BotPalette {
            accent: rgb(0xF59E0B).into(),
            grad_from: rgb(0xFBBF24).into(),
            grad_to: rgb(0xD97706).into(),
            bubble_from: rgb(0xF59E0B).into(),
            bubble_to: rgb(0xEA580C).into(),
            bubble_fg: rgb(0xFFFFFF).into(),
            soft_tint: if dark {
                rgba(0xF59E0B26).into()
            } else {
                rgba(0xF59E0B1A).into()
            },
            ring_glow: rgba(0xFBBF2466).into(),
            hex_from: "#FBBF24",
            hex_to: "#D97706",
            hex_highlight: "#FDE68A",
        },
        BotAvatarColor::Coral => BotPalette {
            accent: rgb(0xF97316).into(),
            grad_from: rgb(0xFB923C).into(),
            grad_to: rgb(0xEA580C).into(),
            bubble_from: rgb(0xF97316).into(),
            bubble_to: rgb(0xE11D48).into(),
            bubble_fg: rgb(0xFFFFFF).into(),
            soft_tint: if dark {
                rgba(0xF9731626).into()
            } else {
                rgba(0xF9731618).into()
            },
            ring_glow: rgba(0xFB923C66).into(),
            hex_from: "#FB923C",
            hex_to: "#EA580C",
            hex_highlight: "#FED7AA",
        },
        BotAvatarColor::Rose => BotPalette {
            accent: rgb(0xF43F5E).into(),
            grad_from: rgb(0xFB7185).into(),
            grad_to: rgb(0xE11D48).into(),
            bubble_from: rgb(0xF43F5E).into(),
            bubble_to: rgb(0xBE123C).into(),
            bubble_fg: rgb(0xFFFFFF).into(),
            soft_tint: if dark {
                rgba(0xF43F5E26).into()
            } else {
                rgba(0xF43F5E18).into()
            },
            ring_glow: rgba(0xFB718566).into(),
            hex_from: "#FB7185",
            hex_to: "#E11D48",
            hex_highlight: "#FECDD3",
        },
        BotAvatarColor::Plum => BotPalette {
            accent: rgb(0xA855F7).into(),
            grad_from: rgb(0xC084FC).into(),
            grad_to: rgb(0x9333EA).into(),
            bubble_from: rgb(0xA855F7).into(),
            bubble_to: rgb(0x7E22CE).into(),
            bubble_fg: rgb(0xFFFFFF).into(),
            soft_tint: if dark {
                rgba(0xA855F728).into()
            } else {
                rgba(0xA855F718).into()
            },
            ring_glow: rgba(0xC084FC66).into(),
            hex_from: "#C084FC",
            hex_to: "#9333EA",
            hex_highlight: "#E9D5FF",
        },
        BotAvatarColor::Slate => BotPalette {
            accent: rgb(0x64748B).into(),
            grad_from: rgb(0x94A3B8).into(),
            grad_to: rgb(0x475569).into(),
            bubble_from: rgb(0x475569).into(),
            bubble_to: rgb(0x334155).into(),
            bubble_fg: rgb(0xFFFFFF).into(),
            soft_tint: if dark {
                rgba(0x94A3B822).into()
            } else {
                rgba(0x64748B18).into()
            },
            ring_glow: rgba(0x94A3B866).into(),
            hex_from: "#94A3B8",
            hex_to: "#475569",
            hex_highlight: "#E2E8F0",
        },
        BotAvatarColor::Obsidian => BotPalette {
            accent: if dark {
                rgb(0x94A3B8).into()
            } else {
                rgb(0x1E293B).into()
            },
            grad_from: rgb(0x334155).into(),
            grad_to: rgb(0x0F172A).into(),
            bubble_from: if dark {
                rgb(0x334155).into()
            } else {
                rgb(0x1E293B).into()
            },
            bubble_to: if dark {
                rgb(0x1E293B).into()
            } else {
                rgb(0x0F172A).into()
            },
            bubble_fg: rgb(0xFFFFFF).into(),
            soft_tint: if dark {
                rgba(0x94A3B81F).into()
            } else {
                rgba(0x1E293B14).into()
            },
            ring_glow: rgba(0x94A3B855).into(),
            hex_from: "#475569",
            hex_to: "#0F172A",
            hex_highlight: "#CBD5E1",
        },
        BotAvatarColor::Monochrome => {
            if dark {
                BotPalette {
                    accent: rgb(0xF5F5F7).into(),
                    grad_from: rgb(0xFFFFFF).into(),
                    grad_to: rgb(0xD4D4D8).into(),
                    bubble_from: rgb(0xF4F4F5).into(),
                    bubble_to: rgb(0xE4E4E7).into(),
                    bubble_fg: rgb(0x111114).into(),
                    soft_tint: rgba(0xFFFFFF1F).into(),
                    ring_glow: rgba(0xFFFFFF66).into(),
                    hex_from: "#FFFFFF",
                    hex_to: "#D4D4D8",
                    hex_highlight: "#FFFFFF",
                }
            } else {
                BotPalette {
                    accent: rgb(0x18181B).into(),
                    grad_from: rgb(0x3F3F46).into(),
                    grad_to: rgb(0x09090B).into(),
                    bubble_from: rgb(0x27272A).into(),
                    bubble_to: rgb(0x18181B).into(),
                    bubble_fg: rgb(0xFFFFFF).into(),
                    soft_tint: rgba(0x18181B14).into(),
                    ring_glow: rgba(0x18181B55).into(),
                    hex_from: "#3F3F46",
                    hex_to: "#09090B",
                    hex_highlight: "#A1A1AA",
                }
            }
        }
        BotAvatarColor::Custom { r, g, b } => {
            let mix = |a: u8, b_val: u8, t: f32| -> u8 {
                ((a as f32) * (1.0 - t) + (b_val as f32) * t)
                    .round()
                    .clamp(0.0, 255.0) as u8
            };
            let pack_rgb = |rr: u8, gg: u8, bb: u8| -> u32 {
                ((rr as u32) << 16) | ((gg as u32) << 8) | (bb as u32)
            };
            let pack_rgba = |rr: u8, gg: u8, bb: u8, aa: u8| -> u32 {
                ((rr as u32) << 24) | ((gg as u32) << 16) | ((bb as u32) << 8) | (aa as u32)
            };
            let (lr, lg, lb) = (mix(r, 255, 0.22), mix(g, 255, 0.22), mix(b, 255, 0.22));
            let (dr, dg, db) = (mix(r, 15, 0.24), mix(g, 23, 0.24), mix(b, 42, 0.24));
            let lum = 0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32;
            BotPalette {
                accent: rgb(pack_rgb(r, g, b)).into(),
                grad_from: rgb(pack_rgb(lr, lg, lb)).into(),
                grad_to: rgb(pack_rgb(dr, dg, db)).into(),
                bubble_from: rgb(pack_rgb(r, g, b)).into(),
                bubble_to: rgb(pack_rgb(dr, dg, db)).into(),
                bubble_fg: if lum > 165.0 {
                    rgb(0x111827).into()
                } else {
                    rgb(0xFFFFFF).into()
                },
                soft_tint: rgba(pack_rgba(r, g, b, if dark { 0x26 } else { 0x18 })).into(),
                ring_glow: rgba(pack_rgba(lr, lg, lb, 0x66)).into(),
                hex_from: "#6366F1",
                hex_to: "#4F46E5",
                hex_highlight: "#C7D2FE",
            }
        }
    }
}

pub const ALL_AVATAR_COLORS: [BotAvatarColor; 11] = [
    BotAvatarColor::Sky,
    BotAvatarColor::Indigo,
    BotAvatarColor::Plum,
    BotAvatarColor::Rose,
    BotAvatarColor::Coral,
    BotAvatarColor::Amber,
    BotAvatarColor::Emerald,
    BotAvatarColor::Teal,
    BotAvatarColor::Slate,
    BotAvatarColor::Obsidian,
    BotAvatarColor::Monochrome,
];

pub fn avatar_color_label(
    color: BotAvatarColor,
    dark: bool,
    locale: BotSpaceLocale,
) -> &'static str {
    match color {
        BotAvatarColor::Sky => locale.tr("Sky", "天蓝", "天藍"),
        BotAvatarColor::Indigo => locale.tr("Indigo", "靛蓝", "靛藍"),
        BotAvatarColor::Plum => locale.tr("Plum", "梅紫", "梅紫"),
        BotAvatarColor::Rose => locale.tr("Rose", "玫红", "玫紅"),
        BotAvatarColor::Coral => locale.tr("Coral", "珊瑚", "珊瑚"),
        BotAvatarColor::Amber => locale.tr("Amber", "琥珀", "琥珀"),
        BotAvatarColor::Emerald => locale.tr("Emerald", "翠绿", "翠綠"),
        BotAvatarColor::Teal => locale.tr("Teal", "青碧", "青碧"),
        BotAvatarColor::Slate => locale.tr("Slate", "石板灰", "石板灰"),
        BotAvatarColor::Obsidian => locale.tr("Obsidian", "曜石黑", "曜石黑"),
        BotAvatarColor::Monochrome => {
            if dark {
                locale.tr("White", "白色", "白色")
            } else {
                locale.tr("Black", "黑色", "黑色")
            }
        }
        BotAvatarColor::Custom { .. } => locale.tr("Custom", "自定义", "自訂"),
    }
}

pub fn reply_style_label(style: BotReplyStyle, locale: BotSpaceLocale) -> &'static str {
    match style {
        BotReplyStyle::Concise => locale.tr("Concise", "简明", "簡明"),
        BotReplyStyle::WarmDetailed => locale.tr("Warm & Detailed", "温和详尽", "溫和詳盡"),
        BotReplyStyle::BulletPoints => locale.tr("Bullet Points", "要点清单", "要點清單"),
        BotReplyStyle::ChattyBurst => locale.tr("Chatty Bursts", "短句连发", "短句連發"),
    }
}

pub fn room_reply_mode_label(
    mode: vibex_core::BotRoomReplyMode,
    locale: BotSpaceLocale,
) -> &'static str {
    match mode {
        vibex_core::BotRoomReplyMode::DefaultBot => {
            locale.tr("Smart Default", "智能默认", "智慧預設")
        }
        vibex_core::BotRoomReplyMode::All => locale.tr("All Members", "全员参与", "全員參與"),
        vibex_core::BotRoomReplyMode::MentionsOnly => {
            locale.tr("Mentions Only", "仅 @提及", "僅 @提及")
        }
    }
}

pub fn autonomy_label(preset: BotAutonomyPreset, locale: BotSpaceLocale) -> &'static str {
    match preset {
        BotAutonomyPreset::Cautious => locale.tr("Cautious", "谨慎确认", "謹慎確認"),
        BotAutonomyPreset::StandardEngineering => locale.tr("Standard", "标准工程", "標準工程"),
        BotAutonomyPreset::HighAutonomy => locale.tr("High Autonomy", "高自治", "高自治"),
    }
}
