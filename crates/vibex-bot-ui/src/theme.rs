//! Curated Apple-grade Light & Dark design tokens and luminous per-Bot
//! gradient palettes for the NSH Bot Space.

use nsh_core::prelude::*;
use vibex_core::{BotAutonomyPreset, BotAvatarColor, BotMascotSpecies, BotReplyStyle};

use crate::bridge::BotSpaceLocale;

/// Complete semantic surface palette for a single appearance mode (Light/Dark).
#[derive(Clone, Copy)]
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
    pub border: Hsla,
    pub border_subtle: Hsla,
    pub border_strong: Hsla,
    pub fg: Hsla,
    pub fg_secondary: Hsla,
    pub fg_muted: Hsla,
    pub primary: Hsla,
    pub primary_fg: Hsla,
    pub success: Hsla,
    pub warning: Hsla,
    pub danger: Hsla,
    pub bot_bubble_bg: Hsla,
    pub bot_bubble_border: Hsla,
    pub scrim: Hsla,
}

impl SpaceTheme {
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
                input_bg: rgb(0x16181E).into(),
                border: rgba(0xFFFFFF16).into(),
                border_subtle: rgba(0xFFFFFF0D).into(),
                border_strong: rgba(0xFFFFFF24).into(),
                fg: rgb(0xF5F6F8).into(),
                fg_secondary: rgb(0xC6CBD4).into(),
                fg_muted: rgb(0x88909E).into(),
                primary: rgb(0x4F8EF7).into(),
                primary_fg: rgb(0xFFFFFF).into(),
                success: rgb(0x34D399).into(),
                warning: rgb(0xFBBF24).into(),
                danger: rgb(0xF87171).into(),
                bot_bubble_bg: rgb(0x181A20).into(),
                bot_bubble_border: rgba(0xFFFFFF14).into(),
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
                border: rgba(0x0F172A17).into(),
                border_subtle: rgba(0x0F172A0D).into(),
                border_strong: rgba(0x0F172A26).into(),
                fg: rgb(0x111318).into(),
                fg_secondary: rgb(0x3F4552).into(),
                fg_muted: rgb(0x6E7685).into(),
                primary: rgb(0x2563EB).into(),
                primary_fg: rgb(0xFFFFFF).into(),
                success: rgb(0x10B981).into(),
                warning: rgb(0xD97706).into(),
                danger: rgb(0xDC2626).into(),
                bot_bubble_bg: rgb(0xF3F4F7).into(),
                bot_bubble_border: rgba(0x0F172A0F).into(),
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
    }
}

pub const ALL_AVATAR_COLORS: [BotAvatarColor; 10] = [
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
];

pub const ALL_MASCOT_SPECIES: [BotMascotSpecies; 6] = BotMascotSpecies::ALL;

pub fn species_label(sp: BotMascotSpecies, locale: BotSpaceLocale) -> &'static str {
    match sp {
        BotMascotSpecies::Fox => locale.tr("Fox", "狐狸", "狐狸"),
        BotMascotSpecies::Owl => locale.tr("Owl", "猫头鹰", "貓頭鷹"),
        BotMascotSpecies::Otter => locale.tr("Otter", "水獭", "水獺"),
        BotMascotSpecies::Cat => locale.tr("Cat", "猫咪", "貓咪"),
        BotMascotSpecies::Bear => locale.tr("Bear", "小熊", "小熊"),
        BotMascotSpecies::Robot => locale.tr("Robot", "机器人", "機器人"),
    }
}

pub fn reply_style_label(style: BotReplyStyle, locale: BotSpaceLocale) -> &'static str {
    match style {
        BotReplyStyle::Concise => locale.tr("Concise", "简明", "簡明"),
        BotReplyStyle::WarmDetailed => locale.tr("Warm & Detailed", "温和详尽", "溫和詳盡"),
        BotReplyStyle::BulletPoints => locale.tr("Bullet Points", "要点清单", "要點清單"),
    }
}

pub fn autonomy_label(preset: BotAutonomyPreset, locale: BotSpaceLocale) -> &'static str {
    match preset {
        BotAutonomyPreset::Cautious => locale.tr("Cautious", "谨慎确认", "謹慎確認"),
        BotAutonomyPreset::StandardEngineering => locale.tr("Standard", "标准工程", "標準工程"),
        BotAutonomyPreset::HighAutonomy => locale.tr("High Autonomy", "高自治", "高自治"),
    }
}
