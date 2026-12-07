//! Layered vector mascot renderer for Vibex Bots.
//!
//! Renders the semantic color tile (with subtle light stroke on dark tiles),
//! layered polychrome SVG mascot species + optional engineering outfit +
//! state-driven expression overlay, strictly holding still at rest.

use gpui::{
    AnyElement, App, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, Styled as _,
    div, img, px, rgb, rgba,
};
use gpui_component::ActiveTheme as _;
use vibex_core::{BotAvatar, BotAvatarColor, BotAvatarKind, BotExpressionState};
use vibex_ui::{
    BotAvatarMotionHint, bot_color_palette, bot_expression_svg_path, bot_outfit_svg_path,
    bot_species_svg_path,
};

/// Returns the semantic tile background color for a Bot avatar.
pub fn bot_tile_color(color: BotAvatarColor) -> Hsla {
    let (r, g, b) = bot_color_palette(color).tile_rgb;
    rgb(((r as u32) << 16) | ((g as u32) << 8) | (b as u32)).into()
}

/// Returns the subtle Bot identity accent color used for 2px left stripes on
/// Bot-owned cards and active sidebar selection marks.
pub fn bot_accent_color(color: BotAvatarColor) -> Hsla {
    let (r, g, b) = bot_color_palette(color).accent_rgb;
    rgb(((r as u32) << 16) | ((g as u32) << 8) | (b as u32)).into()
}

/// Renders a Bot's layered mascot avatar at `size_px` with its live expression.
pub fn render_bot_avatar(
    avatar: &BotAvatar,
    expression: BotExpressionState,
    size_px: f32,
    cx: &App,
) -> AnyElement {
    render_bot_avatar_with_motion(avatar, expression, size_px, false, cx)
}

/// Renders a Bot's layered mascot avatar respecting `reduced_motion` (`P2-T10`).
pub fn render_bot_avatar_with_motion(
    avatar: &BotAvatar,
    expression: BotExpressionState,
    size_px: f32,
    reduced_motion: bool,
    cx: &App,
) -> AnyElement {
    let palette = bot_color_palette(avatar.tile_color);
    let motion = BotAvatarMotionHint::for_state(expression, reduced_motion);
    let radius = (size_px * 0.25).clamp(4.0, 12.0);
    let mut tile = div()
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size_px))
        .rounded(px(radius))
        .overflow_hidden()
        .bg(bot_tile_color(avatar.tile_color));

    if motion.allow_hover_blink {
        tile = tile.hover(|style| style.opacity(0.92));
    }

    if palette.needs_light_stroke && cx.theme().is_dark() {
        tile = tile.border_1().border_color(rgba(0xFFFFFF29));
    } else if motion.allow_completion_pulse {
        tile = tile.border_1().border_color(cx.theme().success);
    } else {
        tile = tile.border_1().border_color(rgba(0x00000014));
    }

    match &avatar.kind {
        BotAvatarKind::Mascot { species } => {
            let species_path = bot_species_svg_path(*species);
            let expression_path = bot_expression_svg_path(expression);
            tile = tile.child(
                img(species_path)
                    .size(px(size_px))
                    .absolute()
                    .inset_0()
                    .flex_none(),
            );
            if let Some(outfit) = avatar.outfit {
                tile = tile.child(
                    img(bot_outfit_svg_path(outfit))
                        .size(px(size_px))
                        .absolute()
                        .inset_0()
                        .flex_none(),
                );
            }
            tile = tile.child(
                img(expression_path)
                    .size(px(size_px))
                    .absolute()
                    .inset_0()
                    .flex_none(),
            );
        }
        BotAvatarKind::Emoji { emoji } => {
            tile = tile.child(
                div()
                    .text_size(px((size_px * 0.56).clamp(11.0, 28.0)))
                    .line_height(px(size_px))
                    .child(emoji.clone()),
            );
        }
        BotAvatarKind::CustomImage { asset_path, .. } => {
            tile = tile.child(
                img(std::path::PathBuf::from(asset_path))
                    .size(px(size_px))
                    .flex_none(),
            );
        }
    }

    tile.into_any_element()
}

/// Returns `(background, foreground)` colors for a right-aligned user chat
/// bubble tinted by the active Bot's identity color, preserving readable
/// contrast in both light and dark themes.
pub fn bot_bubble_colors(color: BotAvatarColor, is_dark: bool) -> (Hsla, Hsla) {
    let palette = bot_color_palette(color);
    let (r, g, b) = if is_dark {
        palette.accent_rgb
    } else {
        palette.tile_rgb
    };
    let bg: Hsla = rgb(((r as u32) << 16) | ((g as u32) << 8) | (b as u32)).into();
    // Relative luminance check (WCAG approximation) to pick crisp white or deep ink foreground.
    let luminance = 0.2126 * (r as f32 / 255.0)
        + 0.7152 * (g as f32 / 255.0)
        + 0.0722 * (b as f32 / 255.0);
    let fg: Hsla = if luminance < 0.56 {
        rgb(0xFFFFFF).into()
    } else {
        rgb(0x141418).into()
    };
    (bg, fg)
}

/// Renders a circular Bot avatar (used in the Bot Space pinned grid, chat list,
/// centered chat header, inline chips, and inspector hero).
pub fn render_bot_avatar_circle(
    avatar: &BotAvatar,
    expression: BotExpressionState,
    size_px: f32,
    cx: &App,
) -> AnyElement {
    let palette = bot_color_palette(avatar.tile_color);
    let mut tile = div()
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size_px))
        .rounded_full()
        .overflow_hidden()
        .bg(bot_tile_color(avatar.tile_color));

    if palette.needs_light_stroke && cx.theme().is_dark() {
        tile = tile.border_1().border_color(rgba(0xFFFFFF29));
    } else {
        tile = tile.border_1().border_color(rgba(0x00000014));
    }

    match &avatar.kind {
        BotAvatarKind::Mascot { species } => {
            let species_path = bot_species_svg_path(*species);
            let expression_path = bot_expression_svg_path(expression);
            tile = tile.child(
                img(species_path)
                    .size(px(size_px))
                    .absolute()
                    .inset_0()
                    .flex_none(),
            );
            if let Some(outfit) = avatar.outfit {
                tile = tile.child(
                    img(bot_outfit_svg_path(outfit))
                        .size(px(size_px))
                        .absolute()
                        .inset_0()
                        .flex_none(),
                );
            }
            tile = tile.child(
                img(expression_path)
                    .size(px(size_px))
                    .absolute()
                    .inset_0()
                    .flex_none(),
            );
        }
        BotAvatarKind::Emoji { emoji } => {
            tile = tile.child(
                div()
                    .text_size(px((size_px * 0.52).clamp(10.0, 28.0)))
                    .line_height(px(size_px))
                    .child(emoji.clone()),
            );
        }
        BotAvatarKind::CustomImage { asset_path, .. } => {
            tile = tile.child(
                img(std::path::PathBuf::from(asset_path))
                    .size(px(size_px))
                    .flex_none(),
            );
        }
    }

    tile.into_any_element()
}

/// Renders a clustered multi-Bot avatar inside a soft circular surface for
/// Group Chats (shows up to 4 member avatars cleanly arranged).
pub fn render_bot_group_avatar(
    members: &[(BotAvatar, BotExpressionState)],
    size_px: f32,
    cx: &App,
) -> AnyElement {
    let mut container = div()
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size_px))
        .rounded_full()
        .overflow_hidden()
        .bg(cx.theme().secondary)
        .border_1()
        .border_color(cx.theme().border.opacity(0.65));

    if members.is_empty() {
        return container.into_any_element();
    }
    if members.len() == 1 {
        return render_bot_avatar_circle(&members[0].0, members[0].1, size_px, cx);
    }

    let count = members.len().min(4);
    let mini = if count == 2 {
        (size_px * 0.54).round()
    } else {
        (size_px * 0.44).round()
    };
    let positions: &[(f32, f32)] = match count {
        2 => &[
            (size_px * 0.08, size_px * 0.14),
            (size_px - mini - size_px * 0.08, size_px - mini - size_px * 0.12),
        ],
        3 => &[
            ((size_px - mini) * 0.5, size_px * 0.07),
            (size_px * 0.08, size_px - mini - size_px * 0.09),
            (size_px - mini - size_px * 0.08, size_px - mini - size_px * 0.09),
        ],
        _ => &[
            (size_px * 0.08, size_px * 0.08),
            (size_px - mini - size_px * 0.08, size_px * 0.08),
            (size_px * 0.08, size_px - mini - size_px * 0.08),
            (size_px - mini - size_px * 0.08, size_px - mini - size_px * 0.08),
        ],
    };

    for (idx, (avatar, expr)) in members.iter().take(count).enumerate() {
        let (left, top) = positions[idx];
        container = container.child(
            div()
                .absolute()
                .left(px(left))
                .top(px(top))
                .rounded_full()
                .border_1()
                .border_color(cx.theme().background)
                .child(render_bot_avatar_circle(avatar, *expr, mini, cx)),
        );
    }

    container.into_any_element()
}
