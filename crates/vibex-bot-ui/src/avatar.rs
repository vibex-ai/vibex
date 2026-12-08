//! Luminous illustrated circular Bot mascot avatars & overlapping group avatars.

use nsh_core::{element::ImageSrc, prelude::*};
use vibex_core::{BotAvatar, BotAvatarKind, BotExpressionState, BotMascotSpecies};

use crate::theme::bot_palette;

/// Builds a rich, luminous circular SVG avatar for a Bot with soft lighting,
/// specular highlight, expressive eyes, and custom mascot silhouette.
pub fn bot_avatar_svg(avatar: &BotAvatar, expression: BotExpressionState, dark: bool) -> String {
    let pal = bot_palette(avatar.tile_color, dark);

    if let BotAvatarKind::Emoji { emoji } = &avatar.kind {
        return format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100">
  <defs>
    <linearGradient id="bg" x1="12%" y1="8%" x2="88%" y2="92%">
      <stop offset="0%" stop-color="{from}"/>
      <stop offset="100%" stop-color="{to}"/>
    </linearGradient>
    <radialGradient id="shine" cx="30%" cy="22%" r="60%">
      <stop offset="0%" stop-color="{hi}" stop-opacity="0.55"/>
      <stop offset="100%" stop-color="{hi}" stop-opacity="0"/>
    </radialGradient>
  </defs>
  <circle cx="50" cy="50" r="49" fill="url(#bg)"/>
  <circle cx="50" cy="50" r="49" fill="url(#shine)"/>
  <text x="50" y="64" text-anchor="middle" font-size="44">{emoji}</text>
</svg>"##,
            from = pal.hex_from,
            to = pal.hex_to,
            hi = pal.hex_highlight,
        );
    }

    let species = match &avatar.kind {
        BotAvatarKind::Mascot { species } => *species,
        BotAvatarKind::CustomImage { .. } | BotAvatarKind::Emoji { .. } => BotMascotSpecies::Fox,
    };

    let ears_and_back = match species {
        BotMascotSpecies::Fox => {
            r##"<polygon points="24,42 30,16 48,30" fill="#FFF7ED" opacity="0.96"/><polygon points="29,36 33,22 43,30" fill="#FDBA74"/><polygon points="76,42 70,16 52,30" fill="#FFF7ED" opacity="0.96"/><polygon points="71,36 67,22 57,30" fill="#FDBA74"/>"##
        }
        BotMascotSpecies::Cat => {
            r##"<polygon points="26,44 28,18 48,32" fill="#FFFFFF" opacity="0.96"/><polygon points="31,38 32,24 43,32" fill="#FDA4AF"/><polygon points="74,44 72,18 52,32" fill="#FFFFFF" opacity="0.96"/><polygon points="69,38 68,24 57,32" fill="#FDA4AF"/>"##
        }
        BotMascotSpecies::Bear | BotMascotSpecies::Otter => {
            r##"<circle cx="30" cy="30" r="11" fill="#FFFBEB" opacity="0.95"/><circle cx="30" cy="30" r="6" fill="#FDE68A"/><circle cx="70" cy="30" r="11" fill="#FFFBEB" opacity="0.95"/><circle cx="70" cy="30" r="6" fill="#FDE68A"/>"##
        }
        BotMascotSpecies::Owl => {
            r##"<polygon points="27,36 25,20 42,29" fill="#FFFFFF" opacity="0.92"/><polygon points="73,36 75,20 58,29" fill="#FFFFFF" opacity="0.92"/>"##
        }
        BotMascotSpecies::Robot => {
            r##"<line x1="50" y1="22" x2="50" y2="33" stroke="#E2E8F0" stroke-width="3.5" stroke-linecap="round"/><circle cx="50" cy="19" r="5" fill="#FDE047"/><rect x="20" y="47" width="8" height="16" rx="4" fill="#E2E8F0"/><rect x="72" y="47" width="8" height="16" rx="4" fill="#E2E8F0"/>"##
        }
    };

    let head_shape = if species == BotMascotSpecies::Robot {
        r##"<rect x="25" y="32" width="50" height="44" rx="14" fill="#F8FAFC" opacity="0.97"/><rect x="31" y="41" width="38" height="22" rx="8" fill="#0F172A" opacity="0.92"/>"##
    } else {
        let head_fill = match species {
            BotMascotSpecies::Fox => "#FFF7ED",
            _ => "#FFFFFF",
        };
        if head_fill == "#FFF7ED" {
            r##"<ellipse cx="50" cy="55" rx="26" ry="23.5" fill="#FFF7ED" opacity="0.97"/>"##
        } else {
            r##"<ellipse cx="50" cy="55" rx="26" ry="23.5" fill="#FFFFFF" opacity="0.97"/>"##
        }
    };

    let eye_ink = if species == BotMascotSpecies::Robot {
        "#38BDF8"
    } else {
        "#1E293B"
    };

    let eyes = match expression {
        BotExpressionState::Paused => format!(
            r##"<path d="M34,52 Q39,55 44,52" stroke="{eye_ink}" stroke-width="2.8" fill="none" stroke-linecap="round"/><path d="M56,52 Q61,55 66,52" stroke="{eye_ink}" stroke-width="2.8" fill="none" stroke-linecap="round"/>"##
        ),
        BotExpressionState::Celebration => format!(
            r##"<path d="M34,53 Q39,46 44,53" stroke="{eye_ink}" stroke-width="3" fill="none" stroke-linecap="round"/><path d="M56,53 Q61,46 66,53" stroke="{eye_ink}" stroke-width="3" fill="none" stroke-linecap="round"/>"##
        ),
        BotExpressionState::Working => format!(
            r##"<circle cx="39" cy="51" r="4.3" fill="{eye_ink}"/><circle cx="61" cy="51" r="4.3" fill="{eye_ink}"/><circle cx="40.5" cy="49.5" r="1.5" fill="#FFFFFF"/><circle cx="62.5" cy="49.5" r="1.5" fill="#FFFFFF"/><path d="M34,44 L44,46" stroke="{eye_ink}" stroke-width="2" stroke-linecap="round" opacity="0.7"/><path d="M66,44 L56,46" stroke="{eye_ink}" stroke-width="2" stroke-linecap="round" opacity="0.7"/>"##
        ),
        _ => format!(
            r##"<circle cx="39" cy="51" r="4.3" fill="{eye_ink}"/><circle cx="61" cy="51" r="4.3" fill="{eye_ink}"/><circle cx="40.6" cy="49.3" r="1.6" fill="#FFFFFF"/><circle cx="62.6" cy="49.3" r="1.6" fill="#FFFFFF"/>"##
        ),
    };

    let mouth_and_beak = match species {
        BotMascotSpecies::Owl => r##"<polygon points="46,56 54,56 50,63" fill="#F59E0B"/>"##,
        BotMascotSpecies::Robot => {
            r##"<rect x="42" y="67" width="16" height="3.2" rx="1.6" fill="#64748B" opacity="0.8"/>"##
        }
        _ => {
            r##"<ellipse cx="50" cy="58" rx="3.2" ry="2.2" fill="#1E293B" opacity="0.88"/><path d="M45,62 Q50,66.5 55,62" stroke="#1E293B" stroke-width="2.2" fill="none" stroke-linecap="round" opacity="0.78"/>"##
        }
    };

    let cheeks = if species == BotMascotSpecies::Robot {
        ""
    } else {
        r##"<ellipse cx="32" cy="58" rx="4.5" ry="2.6" fill="#FB7185" opacity="0.34"/><ellipse cx="68" cy="58" rx="4.5" ry="2.6" fill="#FB7185" opacity="0.34"/>"##
    };

    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100">
  <defs>
    <linearGradient id="bg" x1="12%" y1="8%" x2="88%" y2="92%">
      <stop offset="0%" stop-color="{from}"/>
      <stop offset="100%" stop-color="{to}"/>
    </linearGradient>
    <radialGradient id="shine" cx="30%" cy="22%" r="60%">
      <stop offset="0%" stop-color="{hi}" stop-opacity="0.55"/>
      <stop offset="100%" stop-color="{hi}" stop-opacity="0"/>
    </radialGradient>
  </defs>
  <circle cx="50" cy="50" r="49" fill="url(#bg)"/>
  <circle cx="50" cy="50" r="49" fill="url(#shine)"/>
  {ears_and_back}
  {head_shape}
  {cheeks}
  {eyes}
  {mouth_and_beak}
</svg>"##,
        from = pal.hex_from,
        to = pal.hex_to,
        hi = pal.hex_highlight,
    )
}

/// Renders a crisp circular Bot avatar with optional active ring and working pulse halo.
pub fn bot_avatar_circle(
    avatar: &BotAvatar,
    expression: BotExpressionState,
    size_px: f32,
    dark: bool,
    show_working_halo: bool,
) -> impl IntoElement {
    let svg_markup = bot_avatar_svg(avatar, expression, dark);
    let pal = bot_palette(avatar.tile_color, dark);
    let is_working = show_working_halo && matches!(expression, BotExpressionState::Working);

    view()
        .relative()
        .size(px(size_px))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .child(when(
            move || is_working,
            move || {
                view()
                    .absolute()
                    .inset(px(-3.0))
                    .rounded_full()
                    .border_2()
                    .border_color(pal.accent)
                    .opacity(0.65)
                    .animate_ping()
            },
        ))
        .child(
            view()
                .size(px(size_px))
                .rounded_full()
                .overflow_hidden()
                .shadow_xs()
                .child(
                    image(ImageSrc::svg_markup(&svg_markup))
                        .size(px(size_px))
                        .rounded_full(),
                ),
        )
}

/// Renders a native-IM-style overlapping clustered group avatar (up to 3 member Bots).
pub fn bot_group_avatar(
    members: &[(BotAvatar, BotExpressionState)],
    size_px: f32,
    cutout_bg: Hsla,
    dark: bool,
) -> impl IntoElement {
    let mut container = view()
        .relative()
        .size(px(size_px))
        .flex_shrink_0()
        .rounded_full();

    if members.is_empty() {
        return container
            .bg_linear_to_br()
            .gradient_from(rgb(0x818CF8))
            .gradient_to(rgb(0x4F46E5))
            .items_center()
            .justify_center()
            .child(
                svg(crate::icons::users())
                    .size(px(size_px * 0.48))
                    .text_color(rgb(0xFFFFFF)),
            );
    }

    if members.len() == 1 {
        let (av, exp) = &members[0];
        return container.child(bot_avatar_circle(av, *exp, size_px, dark, false));
    }

    let sub = (size_px * 0.62).round();
    let positions: &[(f32, f32)] = if members.len() == 2 {
        &[(0.0, 0.0), (size_px - sub, size_px - sub)]
    } else {
        &[
            ((size_px - sub) * 0.5, 0.0),
            (0.0, size_px - sub),
            (size_px - sub, size_px - sub),
        ]
    };

    for (idx, (x, y)) in positions.iter().enumerate() {
        if let Some((av, exp)) = members.get(idx) {
            let markup = bot_avatar_svg(av, *exp, dark);
            container = container.child(
                view()
                    .absolute()
                    .left(px(*x))
                    .top(px(*y))
                    .size(px(sub))
                    .rounded_full()
                    .border(px(1.5))
                    .border_color(cutout_bg)
                    .overflow_hidden()
                    .shadow_2xs()
                    .child(
                        image(ImageSrc::svg_markup(&markup))
                            .size(px(sub - 3.0))
                            .rounded_full(),
                    ),
            );
        }
    }

    container
}
