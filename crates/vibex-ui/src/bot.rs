//! Shared visual tokens, semantic palettes, copy labels, and layered SVG asset
//! paths for Vibex Bots across desktop, mobile, and TUI clients.

use vibex_core::{
    BotAutonomyPreset, BotAvatarColor, BotExecutionPolicy, BotExpressionState, BotMascotSpecies,
    BotOutfitId, BotReplyStyle, BotTemplateId,
};

/// RGB color triplet + hex string for a semantic Bot identity tile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BotColorPalette {
    pub color: BotAvatarColor,
    pub label: &'static str,
    pub tile_hex: &'static str,
    pub tile_rgb: (u8, u8, u8),
    pub accent_hex: &'static str,
    pub accent_rgb: (u8, u8, u8),
    pub foreground_hex: &'static str,
    pub needs_light_stroke: bool,
}

pub const BOT_COLOR_PALETTES: [BotColorPalette; 10] = [
    BotColorPalette {
        color: BotAvatarColor::Slate,
        label: "Slate",
        tile_hex: "#475569",
        tile_rgb: (0x47, 0x55, 0x69),
        accent_hex: "#64748B",
        accent_rgb: (0x64, 0x74, 0x8B),
        foreground_hex: "#FFFFFF",
        needs_light_stroke: true,
    },
    BotColorPalette {
        color: BotAvatarColor::Indigo,
        label: "Indigo",
        tile_hex: "#4338CA",
        tile_rgb: (0x43, 0x38, 0xCA),
        accent_hex: "#6366F1",
        accent_rgb: (0x63, 0x66, 0xF1),
        foreground_hex: "#FFFFFF",
        needs_light_stroke: true,
    },
    BotColorPalette {
        color: BotAvatarColor::Sky,
        label: "Sky",
        tile_hex: "#0284C7",
        tile_rgb: (0x02, 0x84, 0xC7),
        accent_hex: "#38BDF8",
        accent_rgb: (0x38, 0xBD, 0xF8),
        foreground_hex: "#FFFFFF",
        needs_light_stroke: false,
    },
    BotColorPalette {
        color: BotAvatarColor::Teal,
        label: "Teal",
        tile_hex: "#0D9488",
        tile_rgb: (0x0D, 0x94, 0x88),
        accent_hex: "#14B8A6",
        accent_rgb: (0x14, 0xB8, 0xA6),
        foreground_hex: "#FFFFFF",
        needs_light_stroke: false,
    },
    BotColorPalette {
        color: BotAvatarColor::Emerald,
        label: "Emerald",
        tile_hex: "#059669",
        tile_rgb: (0x05, 0x96, 0x69),
        accent_hex: "#10B981",
        accent_rgb: (0x10, 0xB9, 0x81),
        foreground_hex: "#FFFFFF",
        needs_light_stroke: false,
    },
    BotColorPalette {
        color: BotAvatarColor::Amber,
        label: "Amber",
        tile_hex: "#D97706",
        tile_rgb: (0xD9, 0x77, 0x06),
        accent_hex: "#F59E0B",
        accent_rgb: (0xF5, 0x9E, 0x0B),
        foreground_hex: "#111827",
        needs_light_stroke: false,
    },
    BotColorPalette {
        color: BotAvatarColor::Coral,
        label: "Coral",
        tile_hex: "#EA580C",
        tile_rgb: (0xEA, 0x58, 0x0C),
        accent_hex: "#FB923C",
        accent_rgb: (0xFB, 0x92, 0x3C),
        foreground_hex: "#FFFFFF",
        needs_light_stroke: false,
    },
    BotColorPalette {
        color: BotAvatarColor::Rose,
        label: "Rose",
        tile_hex: "#E11D48",
        tile_rgb: (0xE1, 0x1D, 0x48),
        accent_hex: "#F43F5E",
        accent_rgb: (0xF4, 0x3F, 0x5E),
        foreground_hex: "#FFFFFF",
        needs_light_stroke: false,
    },
    BotColorPalette {
        color: BotAvatarColor::Plum,
        label: "Plum",
        tile_hex: "#7E22CE",
        tile_rgb: (0x7E, 0x22, 0xCE),
        accent_hex: "#A855F7",
        accent_rgb: (0xA8, 0x55, 0xF7),
        foreground_hex: "#FFFFFF",
        needs_light_stroke: true,
    },
    BotColorPalette {
        color: BotAvatarColor::Obsidian,
        label: "Obsidian",
        tile_hex: "#1E293B",
        tile_rgb: (0x1E, 0x29, 0x3B),
        accent_hex: "#94A3B8",
        accent_rgb: (0x94, 0xA3, 0xB8),
        foreground_hex: "#F8FAFC",
        needs_light_stroke: true,
    },
];

pub fn bot_color_palette(color: BotAvatarColor) -> BotColorPalette {
    BOT_COLOR_PALETTES
        .iter()
        .copied()
        .find(|p| p.color == color)
        .unwrap_or(BOT_COLOR_PALETTES[1])
}

/// Semantic tone for rendering expression chips and status indicators.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BotExpressionTone {
    Neutral,
    Accent,
    Warning,
    Success,
    Muted,
}

pub fn bot_expression_label(state: BotExpressionState) -> &'static str {
    match state {
        BotExpressionState::Idle => "Idle",
        BotExpressionState::Working => "Working",
        BotExpressionState::NeedsYou => "Needs you",
        BotExpressionState::Waiting => "Waiting",
        BotExpressionState::Paused => "Paused",
        BotExpressionState::Celebration => "Done",
    }
}

pub fn bot_expression_tone(state: BotExpressionState) -> BotExpressionTone {
    match state {
        BotExpressionState::Idle => BotExpressionTone::Neutral,
        BotExpressionState::Working => BotExpressionTone::Accent,
        BotExpressionState::NeedsYou => BotExpressionTone::Warning,
        BotExpressionState::Waiting => BotExpressionTone::Neutral,
        BotExpressionState::Paused => BotExpressionTone::Muted,
        BotExpressionState::Celebration => BotExpressionTone::Success,
    }
}

pub fn bot_species_label(species: BotMascotSpecies) -> &'static str {
    match species {
        BotMascotSpecies::Fox => "Fox",
        BotMascotSpecies::Owl => "Owl",
        BotMascotSpecies::Otter => "Otter",
        BotMascotSpecies::Cat => "Cat",
        BotMascotSpecies::Bear => "Bear",
        BotMascotSpecies::Robot => "Robot",
    }
}

pub fn bot_outfit_label(outfit: BotOutfitId) -> &'static str {
    match outfit {
        BotOutfitId::Headphones => "Headphones",
        BotOutfitId::Reviewer => "Reviewer",
        BotOutfitId::Detective => "Detective",
        BotOutfitId::HardHat => "Hard Hat",
        BotOutfitId::Release => "Release",
        BotOutfitId::NightShift => "Night Shift",
        BotOutfitId::Security => "Security",
    }
}

pub fn bot_template_label(template: BotTemplateId) -> &'static str {
    match template {
        BotTemplateId::EngineeringPartner => "Engineering Partner",
        BotTemplateId::PrReviewer => "PR Reviewer",
        BotTemplateId::BugDetective => "Bug Detective",
        BotTemplateId::RepoHealthWatcher => "Repo Health Watcher",
        BotTemplateId::ReleaseAssistant => "Release Assistant",
        BotTemplateId::Custom => "Custom Bot",
    }
}

pub fn bot_reply_style_label(style: BotReplyStyle) -> &'static str {
    match style {
        BotReplyStyle::Concise => "Concise",
        BotReplyStyle::WarmDetailed => "Warm & detailed",
        BotReplyStyle::BulletPoints => "Structured bullets",
    }
}

pub fn bot_autonomy_label(preset: BotAutonomyPreset) -> &'static str {
    match preset {
        BotAutonomyPreset::Cautious => "Cautious (ask before risky actions)",
        BotAutonomyPreset::StandardEngineering => {
            "Standard engineering (worktree edits + ask on push)"
        }
        BotAutonomyPreset::HighAutonomy => "High autonomy (worktree + tests + draft PR)",
    }
}

pub fn bot_execution_policy_label(policy: BotExecutionPolicy) -> &'static str {
    match policy {
        BotExecutionPolicy::DelegateCodeWork => "Brain-hands separation (worktree workers)",
        BotExecutionPolicy::DirectInWorkspace { .. } => "Direct in workspace",
    }
}

/// Asset path for the layered SVG mascot species base layer.
pub fn bot_species_svg_path(species: BotMascotSpecies) -> &'static str {
    match species {
        BotMascotSpecies::Fox => "bots/species/fox.svg",
        BotMascotSpecies::Owl => "bots/species/owl.svg",
        BotMascotSpecies::Otter => "bots/species/otter.svg",
        BotMascotSpecies::Cat => "bots/species/cat.svg",
        BotMascotSpecies::Bear => "bots/species/bear.svg",
        BotMascotSpecies::Robot => "bots/species/robot.svg",
    }
}

/// Asset path for the layered SVG engineering outfit overlay.
pub fn bot_outfit_svg_path(outfit: BotOutfitId) -> &'static str {
    match outfit {
        BotOutfitId::Headphones => "bots/outfits/headphones.svg",
        BotOutfitId::Reviewer => "bots/outfits/reviewer.svg",
        BotOutfitId::Detective => "bots/outfits/detective.svg",
        BotOutfitId::HardHat => "bots/outfits/hard_hat.svg",
        BotOutfitId::Release => "bots/outfits/release.svg",
        BotOutfitId::NightShift => "bots/outfits/night_shift.svg",
        BotOutfitId::Security => "bots/outfits/security.svg",
    }
}

/// Asset path for the layered SVG state-driven expression overlay.
/// Ships all 6 canonical expressions (`idle`, `working`, `needs_you`,
/// `waiting`, `paused`, `celebration`).
pub fn bot_expression_svg_path(state: BotExpressionState) -> &'static str {
    match state {
        BotExpressionState::Idle => "bots/expressions/idle.svg",
        BotExpressionState::Working => "bots/expressions/working.svg",
        BotExpressionState::NeedsYou => "bots/expressions/needs_you.svg",
        BotExpressionState::Waiting => "bots/expressions/waiting.svg",
        BotExpressionState::Paused => "bots/expressions/paused.svg",
        BotExpressionState::Celebration => "bots/expressions/celebration.svg",
    }
}

/// Human-facing label for a `BotItemFilter` tab (never uses trailing ellipsis).
pub fn bot_item_filter_label(filter: vibex_core::BotItemFilter) -> &'static str {
    match filter {
        vibex_core::BotItemFilter::All => "All",
        vibex_core::BotItemFilter::NeedsYou => "Needs you",
        vibex_core::BotItemFilter::InProgress => "In progress",
        vibex_core::BotItemFilter::Waiting => "Waiting",
        vibex_core::BotItemFilter::Planned => "Planned",
        vibex_core::BotItemFilter::Done => "Done",
        vibex_core::BotItemFilter::Canceled => "Canceled",
    }
}

/// Restraint-first micro-interaction hints for Bot avatars (`P2-T10`).
/// Always degrades to `false` when `reduced_motion == true`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BotAvatarMotionHint {
    pub allow_hover_blink: bool,
    pub allow_completion_pulse: bool,
    pub blink_duration_ms: u32,
}

impl BotAvatarMotionHint {
    pub fn for_state(state: BotExpressionState, reduced_motion: bool) -> Self {
        if reduced_motion {
            return Self {
                allow_hover_blink: false,
                allow_completion_pulse: false,
                blink_duration_ms: 0,
            };
        }
        Self {
            allow_hover_blink: !matches!(state, BotExpressionState::Paused),
            allow_completion_pulse: matches!(state, BotExpressionState::Celebration),
            blink_duration_ms: 140,
        }
    }
}

/// Builds a concise, style-consistent prompt for optional AI-generated Bot
/// avatars (`P2-T10`) constrained to flat vector mascot portraits with clean
/// silhouettes that stay legible at `20px`.
pub fn build_ai_avatar_prompt(
    name: &str,
    species: BotMascotSpecies,
    outfit: Option<BotOutfitId>,
    color: BotAvatarColor,
) -> String {
    let palette = bot_color_palette(color);
    let species_label = bot_species_label(species).to_lowercase();
    let outfit_clause = outfit
        .map(|o| format!(" wearing a {}", bot_outfit_label(o).to_lowercase()))
        .unwrap_or_default();
    format!(
        "Minimalist flat vector mascot portrait for an engineering assistant named {name}: \
         friendly {species_label}{outfit_clause}, crisp geometric shapes, centered on a rounded \
         {tile} tile, high contrast, zero text, legible at 20x20px.",
        tile = palette.tile_hex
    )
}

/// Width of the subtle Bot identity accent stripe on Bot-owned cards (px).
pub const BOT_CARD_ACCENT_STRIPE_PX: f32 = 2.0;

/// Embedded layered SVG assets shared across GPUI desktop (`AssetSource`) and
/// native mobile (`ImageSrc::svg_markup`).
pub const BOT_SVG_ASSETS: &[(&str, &[u8])] = &[
    (
        "bots/species/fox.svg",
        include_bytes!("../assets/bots/species/fox.svg"),
    ),
    (
        "bots/species/owl.svg",
        include_bytes!("../assets/bots/species/owl.svg"),
    ),
    (
        "bots/species/otter.svg",
        include_bytes!("../assets/bots/species/otter.svg"),
    ),
    (
        "bots/species/cat.svg",
        include_bytes!("../assets/bots/species/cat.svg"),
    ),
    (
        "bots/species/bear.svg",
        include_bytes!("../assets/bots/species/bear.svg"),
    ),
    (
        "bots/species/robot.svg",
        include_bytes!("../assets/bots/species/robot.svg"),
    ),
    (
        "bots/outfits/headphones.svg",
        include_bytes!("../assets/bots/outfits/headphones.svg"),
    ),
    (
        "bots/outfits/reviewer.svg",
        include_bytes!("../assets/bots/outfits/reviewer.svg"),
    ),
    (
        "bots/outfits/detective.svg",
        include_bytes!("../assets/bots/outfits/detective.svg"),
    ),
    (
        "bots/outfits/hard_hat.svg",
        include_bytes!("../assets/bots/outfits/hard_hat.svg"),
    ),
    (
        "bots/outfits/release.svg",
        include_bytes!("../assets/bots/outfits/release.svg"),
    ),
    (
        "bots/outfits/night_shift.svg",
        include_bytes!("../assets/bots/outfits/night_shift.svg"),
    ),
    (
        "bots/outfits/security.svg",
        include_bytes!("../assets/bots/outfits/security.svg"),
    ),
    (
        "bots/expressions/idle.svg",
        include_bytes!("../assets/bots/expressions/idle.svg"),
    ),
    (
        "bots/expressions/working.svg",
        include_bytes!("../assets/bots/expressions/working.svg"),
    ),
    (
        "bots/expressions/needs_you.svg",
        include_bytes!("../assets/bots/expressions/needs_you.svg"),
    ),
    (
        "bots/expressions/waiting.svg",
        include_bytes!("../assets/bots/expressions/waiting.svg"),
    ),
    (
        "bots/expressions/paused.svg",
        include_bytes!("../assets/bots/expressions/paused.svg"),
    ),
    (
        "bots/expressions/celebration.svg",
        include_bytes!("../assets/bots/expressions/celebration.svg"),
    ),
];

/// Look up an embedded Bot SVG layer by its asset path as UTF-8 markup.
pub fn bot_svg_markup(path: &str) -> Option<&'static str> {
    BOT_SVG_ASSETS
        .iter()
        .find(|(candidate, _)| *candidate == path)
        .and_then(|(_, bytes)| std::str::from_utf8(bytes).ok())
}

fn strip_svg_wrapper(markup: &str) -> &str {
    let start = markup.find('>').map(|idx| idx + 1).unwrap_or(0);
    let end = markup.rfind("</svg>").unwrap_or(markup.len());
    if start < end { &markup[start..end] } else { "" }
}

/// Compose the rounded identity tile, species, outfit, and expression layers
/// into a single self-contained `64x64` SVG document for platforms that render
/// one vector image per avatar (such as native mobile UIKit/Android).
pub fn bot_composite_svg_markup(
    species: BotMascotSpecies,
    outfit: Option<BotOutfitId>,
    expression: BotExpressionState,
    color: BotAvatarColor,
) -> String {
    let palette = bot_color_palette(color);
    let species_inner = bot_svg_markup(bot_species_svg_path(species))
        .map(strip_svg_wrapper)
        .unwrap_or_default();
    let outfit_inner = outfit
        .and_then(|o| bot_svg_markup(bot_outfit_svg_path(o)))
        .map(strip_svg_wrapper)
        .unwrap_or_default();
    let expr_inner = bot_svg_markup(bot_expression_svg_path(expression))
        .map(strip_svg_wrapper)
        .unwrap_or_default();
    let stroke = if palette.needs_light_stroke {
        r#" stroke="rgba(255,255,255,0.22)" stroke-width="1.5""#
    } else {
        ""
    };
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64" width="64" height="64"><rect x="1" y="1" width="62" height="62" rx="14" fill="{tile}"{stroke}/>{species_inner}{outfit_inner}{expr_inner}</svg>"#,
        tile = palette.tile_hex,
    )
}

/// Synthesizes a `256x256` square SVG avatar suitable for IM platform profile
/// sync (Telegram / Discord / Slack / Feishu) from the Bot's idle visual identity.
pub fn bot_im_avatar_svg_markup(
    species: BotMascotSpecies,
    outfit: Option<BotOutfitId>,
    color: BotAvatarColor,
) -> String {
    let base = bot_composite_svg_markup(species, outfit, BotExpressionState::Idle, color);
    base.replace(r#"width="64" height="64""#, r#"width="256" height="256""#)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_color_has_valid_palette_and_no_trailing_ellipsis_in_labels() {
        for color in BotAvatarColor::ALL {
            let p = bot_color_palette(color);
            assert_eq!(p.color, color);
            assert_eq!(p.needs_light_stroke, color.is_dark());
            assert!(p.tile_hex.starts_with('#') && p.tile_hex.len() == 7);
            assert!(!p.label.ends_with('…') && !p.label.ends_with("..."));
        }
        for template in BotTemplateId::ALL {
            let label = bot_template_label(template);
            assert!(!label.ends_with('…') && !label.ends_with("..."));
        }
        for species in BotMascotSpecies::ALL {
            let path = bot_species_svg_path(species);
            assert!(path.starts_with("bots/species/"));
            assert!(bot_svg_markup(path).is_some(), "missing {path}");
        }
        for outfit in BotOutfitId::ALL {
            let path = bot_outfit_svg_path(outfit);
            assert!(path.starts_with("bots/outfits/"));
            assert!(bot_svg_markup(path).is_some(), "missing {path}");
        }
        let mut distinct_expr_paths = std::collections::HashSet::new();
        for expr in [
            BotExpressionState::Idle,
            BotExpressionState::Working,
            BotExpressionState::NeedsYou,
            BotExpressionState::Waiting,
            BotExpressionState::Paused,
            BotExpressionState::Celebration,
        ] {
            let path = bot_expression_svg_path(expr);
            distinct_expr_paths.insert(path);
            assert!(bot_svg_markup(path).is_some(), "missing {path}");
        }
        assert_eq!(distinct_expr_paths.len(), 6);

        let reduced = BotAvatarMotionHint::for_state(BotExpressionState::Celebration, true);
        assert!(!reduced.allow_hover_blink);
        assert!(!reduced.allow_completion_pulse);

        let full = BotAvatarMotionHint::for_state(BotExpressionState::Celebration, false);
        assert!(full.allow_hover_blink);
        assert!(full.allow_completion_pulse);

        let prompt = build_ai_avatar_prompt(
            "Nova",
            BotMascotSpecies::Fox,
            Some(BotOutfitId::Headphones),
            BotAvatarColor::Indigo,
        );
        assert!(prompt.contains("Nova"));
        assert!(prompt.contains("#4338CA"));

        let im_svg = bot_im_avatar_svg_markup(
            BotMascotSpecies::Owl,
            Some(BotOutfitId::Reviewer),
            BotAvatarColor::Teal,
        );
        assert!(im_svg.contains(r#"width="256" height="256""#));
    }
}
